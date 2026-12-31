// Sharing films, music, and pictures: which torrents' and folders' media is shared, whether TVs find it
// (DLNA), the other apitorrent servers whose shared media TVs see here too, the covers, and the
// copies of what plays from those servers.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { Fragment, useCallback, useEffect, useState } from "react";

import { said } from "../i18n/said";
import { mediaApi } from "../api/client";
import type { AddMediaServerRequest } from "../api/generated/AddMediaServerRequest";
import type { ChangeMediaServerRequest } from "../api/generated/ChangeMediaServerRequest";
import type { MediaAddress } from "../api/generated/MediaAddress";
import type { MediaCacheSettings } from "../api/generated/MediaCacheSettings";
import type { MediaCacheStatus } from "../api/generated/MediaCacheStatus";
import type { MediaFolderStatus } from "../api/generated/MediaFolderStatus";
import type { MediaServer } from "../api/generated/MediaServer";
import type { MediaSettings } from "../api/generated/MediaSettings";
import type { MediaStatus } from "../api/generated/MediaStatus";
import type { MediaUdpStatus } from "../api/generated/MediaUdpStatus";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { TvSettings } from "../api/generated/TvSettings";
import type { TvStatus } from "../api/generated/TvStatus";
import { useCapability } from "../components/capabilities";
import { ServerFolderField, ServerFolderPicker } from "../components/ServerFolders";
import { useSpaceContext } from "../spaces/context";
import { AmountInput, CheckCards, ListInput, Note, SettingCard, SettingRow, ToggleRow } from "./controls";
import { GIB, TV_PORT, UDP_PORT, cacheLines, folderLine, sharesOf, tvInterfaces, tvLines, udpLines, withFolder, withShares, withTvInterfaces, type Shares } from "./media";
import { MediaCoversView } from "./MediaCovers";
import { AddressHelp, AddressList } from "./AddressList";
import { address, addressNotes, addressProblem, addressesOf, filledIn, proxyProblem } from "./addresses";
import { MediaRemotes } from "./MediaRemotes";
import { useNetworkOverview } from "./NetworkCard";
import { stateWords } from "./networks";
import type { DraftProps } from "./ServerSections";

const POLL_MS = 5000;

const words = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function MediaCards({ draft, saved, update }: DraftProps) {
  const spaces = useSpaceContext()?.spaces ?? [];
  const { overview } = useNetworkOverview(draft.media.tvs.enabled);
  const proxies = useCapability("media-proxy");
  const [status, setStatus] = useState<MediaStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(
    () =>
      mediaApi.status().then(
        (s) => {
          setStatus(s);
          setError(null);
        },
        (e: unknown) => setError(words(e)),
      ),
    [],
  );
  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), POLL_MS);
    return () => clearInterval(timer);
  }, [load, saved.media]);
  return (
    <>
      <MediaView
        value={draft.media}
        saved={saved.media}
        spaces={spaces}
        interfaces={overview?.interfaces ?? null}
        status={status?.tvs ?? null}
        udp={status?.udp ?? null}
        found={status?.folders ?? []}
        others={(status?.servers.length ?? 0) > 0}
        error={error}
        onChange={(media) => update({ media })}
      />
      <MediaRemotes saved={saved.media} />
      {status && (
        <MediaServersView
          servers={status.servers}
          tvsOn={saved.media.tvs.enabled}
          proxies={proxies}
          onAdd={async (req) => {
            await mediaApi.addServer(req);
            await load();
          }}
          onChange={async (id, change) => {
            await mediaApi.changeServer(id, change);
            await load();
          }}
          onRemove={async (id) => {
            await mediaApi.removeServer(id);
            await load();
          }}
        />
      )}
      <MediaCoversView
        value={draft.media.covers}
        saved={saved.media.covers}
        status={status?.covers ?? null}
        onChange={(covers) => update({ media: { ...draft.media, covers } })}
      />
      <MediaCacheView
        value={draft.media.cache}
        saved={saved.media.cache}
        status={status?.cache ?? null}
        onChange={(cache) => update({ media: { ...draft.media, cache } })}
      />
    </>
  );
}

type SpaceName = { id: number; name: string };

export function MediaView({
  value,
  saved,
  spaces,
  interfaces,
  status,
  udp,
  found,
  others,
  error,
  onChange,
}: {
  value: MediaSettings;
  saved: MediaSettings;
  spaces: readonly SpaceName[];
  /** The server's interfaces; null while they aren't known. */
  interfaces: readonly NetworkInterface[] | null;
  status: TvStatus | null;
  udp: MediaUdpStatus | null;
  /** What is in the shared folders. */
  found: readonly MediaFolderStatus[];
  /** There are other servers whose media TVs see here. */
  others: boolean;
  error: string | null;
  onChange: (v: MediaSettings) => void;
}) {
  const { shared, folders, tvs } = value;
  const setTvs = (patch: Partial<TvSettings>) => onChange({ ...value, tvs: { ...tvs, ...patch } });
  const lines = [...(status && saved.tvs.enabled ? tvLines(status) : []), ...(udp && saved.udp.enabled ? udpLines(udp) : [])];
  return (
    <SettingCard
      title={t`Shared media`}
      description={t`Films, music, and pictures from your torrents and folders, for the TVs, consoles, and players on your network, and for your other apitorrent servers.`}
    >
      {spaces.map((s) => (
        <Fragment key={s.id}>
          <SpaceShares
            space={s}
            only={spaces.length === 1}
            {...sharesOf(shared, s.id)}
            onChange={(now) => onChange({ ...value, shared: withShares(shared, s.id, now) })}
          />
          <SpaceFolders
            space={s}
            only={spaces.length === 1}
            paths={folders.filter((f) => f.space === s.id).map((f) => f.path)}
            found={found}
            onAdd={(path) => onChange({ ...value, folders: withFolder(folders, s.id, path) })}
            onRemove={(path) => onChange({ ...value, folders: folders.filter((f) => f.space !== s.id || f.path !== path) })}
          />
        </Fragment>
      ))}
      <ToggleRow
        label={t`Media server for TVs (DLNA)`}
        description={t`TVs, consoles, and players such as VLC find this server automatically. Files are sent as they are, so a TV plays only the formats it supports.`}
        checked={tvs.enabled}
        onChange={(enabled) => setTvs({ enabled })}
      >
        <Note tone="warn">
          <Trans>DLNA has no sign-in. Everyone on the networks you choose can see and play what is shared, without a password.</Trans>
        </Note>
        <SettingRow label={t`Networks`} description={t`Choose each network your TVs are on. Only devices on those networks can connect.`} wide>
          <InterfacePicker value={tvInterfaces(tvs)} interfaces={interfaces} onChange={(names) => setTvs(withTvInterfaces(names))} />
        </SettingRow>
        <SettingRow label={t`Name`} description={t`What TVs call this server`} htmlFor="s-tv-name">
          <input
            id="s-tv-name"
            className="s-text"
            value={tvs.name}
            maxLength={64}
            placeholder="apitorrent"
            autoComplete="off"
            onChange={(e) => setTvs({ name: e.target.value })}
          />
        </SettingRow>
        <SettingRow
          label={t`Port`}
          description={t`If the server has a firewall, allow this TCP port and UDP port 1900 from your network.`}
          htmlFor="s-tv-port"
        >
          <AmountInput id="s-tv-port" value={tvs.port} max={65535} placeholder={String(TV_PORT)} onChange={(port) => setTvs({ port })} />
        </SettingRow>
        <ToggleRow
          label={t`Subtitle files`}
          description={t`Include subtitle files that come with a film, such as Film.en.srt. Players that look for Film.srt find them too.`}
          checked={tvs.subtitles}
          onChange={(subtitles) => setTvs({ subtitles })}
        />
        {shared.length === 0 && folders.length === 0 && !others && (
          <Note>
            <Trans>Nothing is shared yet, so TVs see an empty server.</Trans>
          </Note>
        )}
      </ToggleRow>
      <ToggleRow
        label={t`Faster transfers to other servers (UDP)`}
        description={t`For other apitorrent servers that copy this media for TVs. Over a long-distance or unreliable connection, UDP can be much faster than HTTPS. Each server measures both and uses the faster one. UDP transfers are encrypted and need the same API token.`}
        checked={value.udp.enabled}
        onChange={(enabled) => onChange({ ...value, udp: { ...value.udp, enabled } })}
      >
        <SettingRow
          label={t`UDP port`}
          description={t`Allow this UDP port in the server's firewall, and forward it on your router if there is one. If your other servers use a relay address, forward this port from the relay to this server too.`}
          htmlFor="s-media-udp-port"
        >
          <AmountInput
            id="s-media-udp-port"
            value={value.udp.port}
            max={65535}
            placeholder={String(UDP_PORT)}
            onChange={(port) => onChange({ ...value, udp: { ...value.udp, port } })}
          />
        </SettingRow>
      </ToggleRow>
      {(lines.length > 0 || error) && (
        <div className="s-row s-state">
          <div className="s-row-text" role="status">
            {lines.map((l) => (
              <div key={l.text} className={l.problem ? "error-text" : "s-row-desc"}>
                {said(l.text)}
              </div>
            ))}
            {error && <div className="error-text">{said(error)}</div>}
          </div>
        </div>
      )}
    </SettingCard>
  );
}

function SpaceShares({
  space,
  only,
  shares,
  labels,
  onChange,
}: {
  space: SpaceName;
  /** There are no other spaces, so its name says nothing. */
  only: boolean;
  shares: Shares;
  labels: string[];
  onChange: (now: "everything" | string[]) => void;
}) {
  // Labels were asked for and none is typed yet, which is still nothing.
  const [typing, setTyping] = useState(false);
  const shown = shares === "nothing" && typing ? "labels" : shares;
  const options: { value: Shares; label: string }[] = [
    { value: "nothing", label: t({ message: "Nothing", context: "what is shared" }) },
    { value: "labels", label: t`Some labels` },
    { value: "everything", label: t({ message: "Everything", context: "what is shared" }) },
  ];
  const id = `s-share-${space.id}`;
  const label = only ? t`What is shared` : t`Shared from ${{ space: space.name }}`;
  return (
    <>
      <SettingRow label={label}>
        <div className="segmented" role="radiogroup" aria-label={label}>
          {options.map((o) => (
            <button
              key={o.value}
              type="button"
              role="radio"
              aria-checked={o.value === shown}
              className={o.value === shown ? "active" : undefined}
              onClick={() => {
                setTyping(o.value === "labels");
                if (o.value !== shown) onChange(o.value === "everything" ? "everything" : []);
              }}
            >
              {o.label}
            </button>
          ))}
        </div>
      </SettingRow>
      {shown === "labels" && (
        <div className="s-nested">
          <SettingRow label={t`Labels`} description={t`Separated by commas. Each is a folder on the TV.`} htmlFor={id}>
            <ListInput
              id={id}
              value={labels}
              onChange={(now) => {
                setTyping(true);
                onChange(now);
              }}
            />
          </SettingRow>
        </div>
      )}
    </>
  );
}

/** Folders on the server that a space shares, for files that belong to no torrent. */
function SpaceFolders({
  space,
  only,
  paths,
  found,
  onAdd,
  onRemove,
}: {
  space: SpaceName;
  only: boolean;
  paths: string[];
  found: readonly MediaFolderStatus[];
  onAdd: (path: string) => void;
  onRemove: (path: string) => void;
}) {
  const [picking, setPicking] = useState(false);
  return (
    <>
      <SettingRow
        label={only ? t`Shared folders` : t`Folders shared from ${{ space: space.name }}`}
        description={t`For films, music, and pictures on the server that aren't in a torrent. Files here that belong to a torrent are shared only if that torrent is. apitorrent only reads these folders, and never changes or deletes files in them.`}
      >
        <button type="button" onClick={() => setPicking(true)}>
          <Trans>Add a folder…</Trans>
        </button>
      </SettingRow>
      {paths.length > 0 && (
        <div className="s-nested">
          {paths.map((path) => {
            const line = folderLine(path, found);
            return (
              <SettingRow key={path} label={path} description={line && <span className={line.problem ? "error-text" : undefined}>{said(line.text)}</span>}>
                <button type="button" aria-label={t`Remove ${{ name: path }}`} onClick={() => onRemove(path)}>
                  <Trans>Remove</Trans>
                </button>
              </SettingRow>
            );
          })}
        </div>
      )}
      {picking && (
        <ServerFolderPicker
          title={t`Folder to share`}
          start={paths.at(-1)}
          onPick={(path) => {
            onAdd(path);
            setPicking(false);
          }}
          onCancel={() => setPicking(false)}
        />
      )}
    </>
  );
}

function InterfacePicker({ value, interfaces, onChange }: { value: string[]; interfaces: readonly NetworkInterface[] | null; onChange: (names: string[]) => void }) {
  const known = interfaces ?? [];
  const names = known.filter((i) => i.up && i.addresses.some((a) => a.includes("."))).map((i) => i.name);
  // Those that were chosen stay in the list while they aren't there.
  names.push(...value.filter((v) => !names.includes(v)));
  if (names.length === 0) {
    return <span className="muted">{interfaces ? <Trans>The server has no network interface with an IPv4 address.</Trans> : <Trans>Loading…</Trans>}</span>;
  }
  return (
    <CheckCards
      label={t`Networks for TVs`}
      columns={2}
      value={value}
      options={names.map((name) => ({ value: name, label: name, description: stateWords(name, undefined, known)?.text }))}
      onChange={onChange}
    />
  );
}

/** Copies of what TVs play from other servers. Unlike those, it is saved with the page. */
export function MediaCacheView({
  value,
  saved,
  status,
  onChange,
}: {
  value: MediaCacheSettings;
  saved: MediaCacheSettings;
  status: MediaCacheStatus | null;
  onChange: (v: MediaCacheSettings) => void;
}) {
  const set = (patch: Partial<MediaCacheSettings>) => onChange({ ...value, ...patch });
  const lines = status && saved.enabled ? cacheLines(status) : [];
  const deletes = saved.enabled && (status?.size ?? 0) > 0 && (!value.enabled || value.folder.trim() !== saved.folder);
  return (
    <SettingCard
      title={t`Copies from other servers`}
      description={t`Keep films and music from your other servers playing when the connection to them is slow or drops.`}
    >
      <ToggleRow
        label={t`Keep a copy of what plays`}
        description={t`When a film or song starts playing, this server downloads all of it as fast as it can, and the TV plays the copy. Once the file finishes downloading, it plays to the end even if the other server is unreachable, and you can start it again from the same folder on the TV.`}
        checked={value.enabled}
        onChange={(enabled) => set({ enabled })}
      >
        <SettingRow
          label={t`Size limit`}
          description={t`When space is needed, apitorrent deletes the copies played longest ago first, and never one that is playing. Leave blank to use the whole disk, keeping at least 5 GiB free (or “Keep free on each disk” in Settings → Files, if higher).`}
          htmlFor="s-cache-size"
        >
          <AmountInput id="s-cache-size" value={Math.round((value.maxSize / GIB) * 100) / 100} unit={t`GiB`} placeholder={t`No limit`} onChange={(gib) => set({ maxSize: Math.round(gib * GIB) })} />
        </SettingRow>
        <SettingRow
          label={t`Folder for the copies`}
          description={t`A folder on this server, but not one that torrents download to. Leave blank to use apitorrent's data folder.`}
          htmlFor="s-cache-folder"
          wide
        >
          <ServerFolderField
            id="s-cache-folder"
            className="s-text"
            value={value.folder}
            spellCheck={false}
            autoComplete="off"
            pickerTitle={t`Folder for the copies`}
            onChange={(folder) => set({ folder })}
          />
        </SettingRow>
      </ToggleRow>
      {deletes && (
        <Note tone="warn">
          <Trans>Saving this change deletes existing copies. The originals on your other servers stay.</Trans>
        </Note>
      )}
      {lines.length > 0 && (
        <div className="s-row s-state">
          <div className="s-row-text" role="status">
            {lines.map((l) => (
              <div key={l.text} className={l.problem ? "error-text" : "s-row-desc"}>
                {said(l.text)}
              </div>
            ))}
          </div>
        </div>
      )}
    </SettingCard>
  );
}

const EMPTY = { name: "", url: "", token: "", pairingCode: "", proxy: "" };

/** Whether large files come by this address now. */
function inUse(s: MediaServer, a: MediaAddress): string[] {
  // With a single address, only UDP is worth a word.
  if (s.fastestUrl === null) return s.overUdp && a.transport === null ? [t`using UDP`] : [];
  if (a.url !== s.fastestUrl || a.proxy !== (s.fastestProxy ?? null) || a.transport === (s.overUdp ? "tcp" : "udp")) return [];
  return [s.overUdp && a.transport === null ? t`in use, over UDP` : t`in use`];
}

export function MediaServersView({
  servers,
  tvsOn,
  proxies,
  onAdd,
  onChange,
  onRemove,
  initialAdding = false,
  initialEditing = null,
}: {
  servers: readonly MediaServer[];
  /** TVs can find this server, and so the media of the others. */
  tvsOn: boolean;
  /** This server can reach the others through a proxy. */
  proxies: boolean;
  onAdd: (req: AddMediaServerRequest) => Promise<void>;
  /** `addresses` are all of them; `token` is null to keep the one it has. */
  onChange: (id: string, change: ChangeMediaServerRequest) => Promise<void>;
  onRemove: (id: string) => Promise<void>;
  initialAdding?: boolean;
  /** The server that is being edited. */
  initialEditing?: string | null;
}) {
  const [adding, setAdding] = useState(initialAdding);
  const [form, setForm] = useState(EMPTY);
  const [removing, setRemoving] = useState<string | null>(null);
  const [editing, setEditing] = useState(initialEditing);
  const [newToken, setNewToken] = useState("");
  const [addresses, setAddresses] = useState<MediaAddress[]>(() => {
    const s = servers.find((s) => s.id === initialEditing);
    return (s && addressesOf(s)) ?? [];
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (change: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await change();
      return true;
    } catch (e) {
      setError(words(e));
      return false;
    } finally {
      setBusy(false);
    }
  };
  const close = () => {
    setAdding(false);
    setForm(EMPTY);
    setError(null);
  };
  const wrongProxy = form.proxy.trim() === "" ? null : proxyProblem(form.proxy);
  const ready = wrongProxy === null && form.name.trim() !== "" && form.url.trim() !== "" && form.token.trim() !== "";
  const add = async () => {
    const req = { name: form.name.trim(), url: form.url.trim(), token: form.token.trim(), pairingCode: form.pairingCode.trim() || null, proxy: form.proxy.trim() || null };
    if (await run(() => onAdd(req))) close();
  };
  const remove = async (id: string) => {
    if (await run(() => onRemove(id))) setRemoving(null);
  };
  const edit = (id: string | null, all: MediaAddress[] = []) => {
    setEditing(id);
    setAddresses(all);
    setNewToken("");
    setError(null);
  };
  const save = async (id: string) => {
    if (await run(() => onChange(id, { addresses: filledIn(addresses), token: newToken.trim() || null }))) edit(null);
  };
  const problem = addressProblem(addresses);
  const field = (key: keyof typeof EMPTY, more: { placeholder?: string; type?: "password" } = {}) => (
    <input
      id={`s-ms-${key}`}
      className="s-text"
      type={more.type ?? "text"}
      value={form[key]}
      placeholder={more.placeholder}
      spellCheck={false}
      autoCapitalize="off"
      autoComplete="off"
      onChange={(e) => setForm({ ...form, [key]: e.target.value })}
      onKeyDown={(e) => {
        if (e.key === "Enter" && ready && !busy) void add();
      }}
    />
  );
  return (
    <SettingCard
      title={t`Media from other servers`}
      description={t`Show shared media from your other apitorrent servers, such as a seedbox, each as a folder on your TV. Files play through this server. Changes here apply at once.`}
      footer={
        adding ? (
          <div className="actions">
            <button type="button" className="primary" disabled={busy || !ready} onClick={() => void add()}>
              <Trans>Add server</Trans>
            </button>
            <button type="button" disabled={busy} onClick={close}>
              <Trans>Cancel</Trans>
            </button>
          </div>
        ) : (
          <button type="button" onClick={() => setAdding(true)}>
            <Trans>+ Add server</Trans>
          </button>
        )
      }
    >
      {servers.length > 0 && !tvsOn && (
        <Note>
          <Trans>TVs don&apos;t see these servers yet: &quot;Media server for TVs (DLNA)&quot; above is off.</Trans>
        </Note>
      )}
      {servers.map((s) => {
        const all = addressesOf(s);
        return (
        <Fragment key={s.id}>
          <SettingRow
            label={s.name}
            description={
              <>
                {(all ?? [s.url, ...s.otherUrls].map(address)).map((a) => (
                  <div key={`${a.url} ${a.transport} ${a.proxy}`}>{[a.url, ...addressNotes(a), ...inUse(s, a)].join(" · ")}</div>
                ))}
                {s.problem && <div className="error-text">{t`Its media can't be shown: ${{ problem: s.problem }}`}</div>}
                {removing === s.id && (
                  <div>
                    <Trans>TVs will no longer see its media here. The token still works until you revoke it on that server.</Trans>
                  </div>
                )}
              </>
            }
          >
            {removing === s.id ? (
              <div className="actions">
                <button type="button" className="danger-outline" disabled={busy} onClick={() => void remove(s.id)}>
                  <Trans>Remove</Trans>
                </button>
                <button type="button" disabled={busy} onClick={() => setRemoving(null)}>
                  <Trans>Cancel</Trans>
                </button>
              </div>
            ) : (
              <div className="actions">
                {editing !== s.id && all && (
                  <button type="button" aria-label={t`Edit ${{ name: s.name }}`} disabled={busy} onClick={() => edit(s.id, all)}>
                    <Trans>Edit</Trans>
                  </button>
                )}
                <button type="button" aria-label={t`Remove ${{ name: s.name }}`} onClick={() => setRemoving(s.id)}>
                  <Trans>Remove</Trans>
                </button>
              </div>
            )}
          </SettingRow>
          {editing === s.id && (
            <>
            <SettingRow label={t`Addresses of ${{ name: s.name }}`} description={<AddressHelp value={addresses} />} htmlFor="s-ms-address" wide>
              <AddressList id="s-ms-address" value={addresses} proxies={proxies} onChange={setAddresses} />
              {problem && (
                <p className="error-text" role="alert">
                  {said(problem)}
                </p>
              )}
            </SettingRow>
            <SettingRow label={t`New API token`} description={t`If the token was replaced on that server, paste the new one here. Leave blank to keep the current token.`} htmlFor="s-ms-new-token">
              <input
                id="s-ms-new-token"
                className="s-text"
                type="password"
                value={newToken}
                spellCheck={false}
                autoCapitalize="off"
                autoComplete="off"
                onChange={(e) => setNewToken(e.target.value)}
              />
              <div className="actions">
                <button type="button" className="primary" disabled={busy || problem !== null || filledIn(addresses).length === 0} onClick={() => void save(s.id)}>
                  <Trans>Save</Trans>
                </button>
                <button type="button" disabled={busy} onClick={() => edit(null)}>
                  <Trans>Cancel</Trans>
                </button>
              </div>
            </SettingRow>
            </>
          )}
        </Fragment>
        );
      })}
      {adding && (
        <>
          <Note>
            <Trans>
              On the other server, open Settings → Media, choose what to share, and save. DLNA doesn&apos;t need to be on there. Then create a token under Shared media access. It can read
              shared media and nothing else.
            </Trans>
          </Note>
          <SettingRow label={t`Name`} description={t`The folder name shown on your TV`} htmlFor="s-ms-name">
            {field("name", { placeholder: t`Seedbox` })}
          </SettingRow>
          <SettingRow label={t`Address`} description={t`It must start with https://`} htmlFor="s-ms-url">
            {field("url", { placeholder: "https://seedbox.example.org" })}
          </SettingRow>
          <SettingRow label={t`API token`} htmlFor="s-ms-token">
            {field("token", { type: "password" })}
          </SettingRow>
          <SettingRow label={t`Pairing code`} description={t`Only if the other server uses a self-signed certificate. Find the code there, in Settings → HTTPS.`} htmlFor="s-ms-pairingCode">
            {field("pairingCode")}
          </SettingRow>
          {proxies && (
            <SettingRow
              label={t`Proxy`}
              description={t`Only if this server needs a proxy to reach the other one. Enter an address that starts with socks5h://, socks5://, or http://, or enter "system" for the proxy set on the computer this server runs on.`}
              htmlFor="s-ms-proxy"
            >
              {field("proxy", { placeholder: "socks5h://127.0.0.1:1080" })}
              {wrongProxy && (
                <p className="error-text" role="alert">
                  {said(wrongProxy)}
                </p>
              )}
            </SettingRow>
          )}
        </>
      )}
      {error && <p className="error-text">{said(error)}</p>}
    </SettingCard>
  );
}
