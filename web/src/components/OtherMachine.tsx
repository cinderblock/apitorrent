// Moving torrents here from a client on another machine: signing in there over SSH, a card for
// each client found there, and the moves themselves. Torrents move one at a time, so some run
// there and some run here until a move is done: every part of this says where each one is.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useMemo, useState, type FormEvent } from "react";

import { said } from "../i18n/said";
import { ApiRequestError, api } from "../api/client";
import type { ClientInstall } from "../api/generated/ClientInstall";
import type { ConnectMachineAnswer } from "../api/generated/ConnectMachineAnswer";
import type { ImportPreview } from "../api/generated/ImportPreview";
import type { MachineConnection } from "../api/generated/MachineConnection";
import type { Move } from "../api/generated/Move";
import type { RemoteMachine } from "../api/generated/RemoteMachine";
import type { StorageVolume } from "../api/generated/StorageVolume";
import { formatBytes } from "../format";
import { listAnd } from "../i18n/list";
import { trackJob, useJob } from "../jobs";
import { useSpaceContext } from "../spaces/context";
import { ClientLoginFields, NO_LOGIN, isBlocked, loginOf, type LoginDraft } from "./ClientLoginFields";
import { DEFAULT_OPTIONS, NO_FILTER, importable, matches, within } from "./clientImport";
import { clientName } from "./clients";
import { JobProgress } from "./JobProgress";
import { bytesToCopy, countLines, hasMore, isMoving, leftText, machineName, volumeOf, whereIs } from "./moveModel";
import { ServerFolderField } from "./ServerFolders";
import { SkippedList } from "./SkippedList";

function message(e: unknown): string {
  return e instanceof ApiRequestError ? e.message : String(e);
}

// oxlint-disable-next-line lingui/no-unlocalized-strings -- a command
const SHOW_KEY = "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub";

/** How often a running move is read. */
const POLL_MS = 2000;

/** The space's moves from other machines, and the way to start one. */
export function OtherMachine() {
  const slug = useSpaceContext()?.current.slug ?? null;
  const [moves, setMoves] = useState<Move[]>([]);
  const [connection, setConnection] = useState<MachineConnection | null>(null);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => {
    api.moves(slug).then(
      (m) => {
        setMoves(m);
        setError(null);
      },
      (e: unknown) => setError(message(e)),
    );
  }, [slug]);
  useEffect(load, [load]);
  const running = moves.some((m) => m.job !== null);
  const readable = connection?.clients.filter((c) => c.problem === null) ?? [];
  const closed = connection?.clients.filter((c) => c.problem !== null) ?? [];
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(load, POLL_MS);
    return () => clearInterval(timer);
  }, [running, load]);

  /** Signing in again ends the connection there was. */
  const renew = (c: MachineConnection) => setConnection((old) => old && machineName(old.machine) === machineName(c.machine) ? c : old);
  const shown = connection ? readable.filter((c) => !moves.some((m) => isMoving(m, c, connection.machine))) : [];

  return (
    <div className="found-cards">
      {moves.map((m) => (
        <MoveCard key={m.id} slug={slug} move={m} onChange={load} onConnected={renew} />
      ))}
      {error && <p className="error-text">{said(error)}</p>}
      {connection ? (
        <>
          {(shown.length > 0 || readable.length === 0) && <p>
            {readable.length === 0 ? (
              <Trans>No client that this account can read was found on {ph({ machine: machineName(connection.machine) })}. apitorrent looks in the usual folders of the account you signed in with.</Trans>
            ) : (
              <Trans>Found on {ph({ machine: machineName(connection.machine) })}:</Trans>
            )}
          </p>}
          {shown.map((c) => (
            <ThereCard key={`${c.client}:${c.configDir}`} slug={slug} install={c} connection={connection} busy={running} onStart={load} />
          ))}
          {closed.length > 0 && (
            <details>
              <summary className="muted">{plural({ clients: closed.length }, { one: "# more couldn't be read", other: "# more couldn't be read" })}</summary>
              <SkippedList skipped={closed.map((c) => ({ name: `${clientName(c.client)} (${c.configDir})`, reason: c.problem ?? "" }))} />
            </details>
          )}
          <div className="actions">
            <button type="button" onClick={() => setConnection(null)}><Trans>Connect to another machine…</Trans></button>
          </div>
        </>
      ) : open ? (
        <section className="found-card">
          <SignIn slug={slug} onConnected={setConnection} onCancel={() => setOpen(false)} />
        </section>
      ) : (
        <div>
          <button type="button" onClick={() => setOpen(true)}><Trans>Move from another machine…</Trans></button>
        </div>
      )}
    </div>
  );
}

/** Signing in to a machine. `known`: the one it has to be, and its key. */
export function SignIn({ slug, known, onConnected, onCancel }: { slug: string | null; known?: { machine: RemoteMachine; fingerprint: string }; onConnected: (c: MachineConnection) => void; onCancel: () => void }) {
  const machine = known?.machine;
  const [host, setHost] = useState(machine?.host ?? "");
  const [port, setPort] = useState(String(machine?.port ?? 22));
  const [username, setUsername] = useState(machine?.username ?? "");
  const [password, setPassword] = useState("");
  // The line for a key of apitorrent's own, instead of a password.
  const [keyLine, setKeyLine] = useState<string | null>(null);
  const [answer, setAnswer] = useState<ConnectMachineAnswer | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const target = (): RemoteMachine => ({ host: host.trim(), port: Number(port), username: username.trim() });
  const filled = host.trim() !== "" && username.trim() !== "" && Number(port) > 0 && Number(port) < 65536;
  const unknown = answer?.kind === "newHost" || answer?.kind === "changedHost" ? answer : null;

  async function run(work: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }

  const connect = (fingerprint: string | null) =>
    run(async () => {
      const a = await api.connectMachine({ machine: target(), password: keyLine === null ? password : null, fingerprint }, slug);
      setAnswer(a);
      if (a.kind === "connected") onConnected(a.connection);
    });

  function submit(e: FormEvent) {
    e.preventDefault();
    // Without a confirmed key, only the machine's own key is asked for.
    void connect(known?.fingerprint ?? null);
  }

  /** Another machine's key isn't this one's. */
  function changed(set: (v: string) => void, value: string) {
    set(value);
    setAnswer(null);
    setKeyLine(null);
  }

  return (
    <form className="other-machine" onSubmit={submit}>
      <p>
        <Trans>apitorrent signs in to the other machine over SSH, with the account your client runs under. It only reads files there, and asks the client to stop each torrent when it is ready here.</Trans>
      </p>
      <div className="field-row">
        <label className="field grow">
          <span><Trans>Address</Trans></span>
          <input value={host} required readOnly={machine !== undefined} placeholder="old-box.example" autoCapitalize="none" autoComplete="off" spellCheck={false} onChange={(e) => changed(setHost, e.target.value)} />
        </label>
        <label className="field">
          <span><Trans>SSH port</Trans></span>
          <input value={port} required readOnly={machine !== undefined} inputMode="numeric" size={5} onChange={(e) => changed(setPort, e.target.value)} />
        </label>
      </div>
      <div className="field-row">
        <label className="field grow">
          <span><Trans>Username</Trans></span>
          <input value={username} required readOnly={machine !== undefined} autoCapitalize="none" autoComplete="off" spellCheck={false} onChange={(e) => changed(setUsername, e.target.value)} />
        </label>
        {keyLine === null && (
          <label className="field grow">
            <span><Trans>Password</Trans></span>
            <input type="password" value={password} autoComplete="off" onChange={(e) => setPassword(e.target.value)} />
          </label>
        )}
      </div>
      {keyLine === null ? (
        <p className="hint">
          <Trans>The password is kept in memory only. If apitorrent restarts, sign in again to continue.</Trans>{" "}
          <button type="button" className="link" disabled={!filled || busy} onClick={() => void run(async () => setKeyLine((await api.machineKey(target(), slug)).authorizedLine))}>
            <Trans>Use a key instead</Trans>
          </button>
        </p>
      ) : (
        <div className="found-card-note">
          <p><Trans>Add this line to <code>~/.ssh/authorized_keys</code> on that machine, then click Connect. This login key can read files and open connections on that machine, such as to the client. It can&apos;t run commands.</Trans></p>
          <textarea readOnly rows={3} value={keyLine} aria-label={t`Line for authorized_keys`} onFocus={(e) => e.target.select()} />
          <p className="hint">
            <Trans>With a key, a move continues on its own if apitorrent restarts. Once everything has moved, apitorrent deletes its copy of the key, and you can remove the line there.</Trans>{" "}
            <button type="button" className="link" onClick={() => setKeyLine(null)}><Trans>Use a password instead</Trans></button>
          </p>
        </div>
      )}
      {unknown && (
        <div className="found-card-note">
          {unknown.kind === "newHost" ? (
            <p><Trans>Is this the right machine? Its server fingerprint is:</Trans></p>
          ) : (
            <p className="error-text">{said(unknown.message)}</p>
          )}
          <p><code>{unknown.fingerprint}</code></p>
          <p className="hint"><Trans>Your provider may list it. On that machine, this command shows it:</Trans> <code>{SHOW_KEY}</code></p>
        </div>
      )}
      {(answer?.kind === "refused" || answer?.kind === "unreachable") && <p className="error-text">{said(answer.message)}</p>}
      {error && <p className="error-text">{said(error)}</p>}
      <div className="actions">
        <button type="button" onClick={onCancel}><Trans>Cancel</Trans></button>
        {unknown ? (
          <button type="button" className="primary" disabled={busy || !filled} onClick={() => void connect(unknown.fingerprint)}>
            {busy ? t`Connecting…` : unknown.kind === "newHost" ? t`Trust this fingerprint and connect` : t`Trust the new fingerprint and connect`}
          </button>
        ) : (
          <button type="submit" className="primary" disabled={busy || !filled || (keyLine === null && password === "")}>
            {busy ? t`Connecting…` : t`Connect`}
          </button>
        )}
      </div>
    </form>
  );
}

/** A client on the other machine, with what moving its torrents does. */
function ThereCard({ slug, install: f, connection, busy: moving, onStart }: { slug: string | null; install: ClientInstall; connection: MachineConnection; busy: boolean; onStart: () => void }) {
  const ctx = useSpaceContext();
  const client = clientName(f.client);
  const { host } = connection.machine;
  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [volumes, setVolumes] = useState<StorageVolume[]>([]);
  const [to, setTo] = useState(ctx?.current.downloadDir ?? "");
  const [picking, setPicking] = useState(false);
  const [name, setName] = useState("");
  const [left, setLeft] = useState<ReadonlySet<string>>(new Set());
  const [login, setLogin] = useState<LoginDraft>(NO_LOGIN);
  const [busy, setBusy] = useState(false);
  const [looks, setLooks] = useState(0);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let gone = false;
    setError(null);
    api.previewImport(f.client, { configDir: f.configDir, pathMap: [], newSpace: false, connection: connection.id }, slug).then(
      (p) => !gone && setPreview(p),
      (e: unknown) => !gone && setError(message(e)),
    );
    // Without it, only the free space isn't shown: each torrent is checked before it is copied.
    api.storage().then((v) => !gone && setVolumes(v), () => undefined);
    return () => {
      gone = true;
    };
  }, [f, connection, slug, looks]);

  const can = useMemo(() => preview?.torrents.filter((x) => !x.present && importable(x)) ?? [], [preview]);
  const come = can.filter((x) => !left.has(x.id));
  const head = (
    <div className="found-card-head">
      <strong>{f.name === client ? client : `${client} · ${f.name}`}</strong>
      <code>{f.configDir}</code>
    </div>
  );
  if (!preview) {
    return (
      <section className="found-card">
        {head}
        {error ? <p className="error-text">{said(error)}</p> : <p className="muted"><Trans>Looking at its torrents…</Trans></p>}
        {error && <div className="actions"><button type="button" onClick={() => setLooks((n) => n + 1)}><Trans>Try again</Trans></button></div>}
      </section>
    );
  }

  const running = come.filter((x) => !x.paused).length;
  const stopped = come.length - running;
  const here = preview.torrents.filter((x) => x.present).length;
  const cannot = preview.torrents.filter((x) => !x.present && !importable(x)).map((x) => ({ name: x.name, reason: x.problem ?? "" }));
  const hosts = [...new Set(come.filter((x) => x.private).flatMap((x) => x.trackers))].sort();
  const bytes = bytesToCopy(come);
  const disk = volumeOf(to, volumes);
  const short = disk !== null && bytes > disk.available;
  const outside = !within(to.trim(), ctx?.current.storageRoots ?? []);
  // It has to be stopped there before anything starts here.
  const blocked = running > 0 && isBlocked(preview.reach);

  async function start() {
    setBusy(true);
    setError(null);
    try {
      const filter = { labels: [], excludeLabels: [], trackers: [], savePaths: [], complete: null, paused: null, name: null, ids: come.map((x) => x.id) };
      const move = await api.startMove(f.client, { connection: connection.id, configDir: f.configDir, destination: to.trim(), filter, options: DEFAULT_OPTIONS, login: loginOf(login) }, slug);
      if (move.job !== null) trackJob(slug, await api.job(slug, move.job));
      setLooks((n) => n + 1);
      onStart();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }

  const listed = can.filter((x) => matches(x, { ...NO_FILTER, name }));
  const tick = (ids: string[], on: boolean) =>
    setLeft((s) => {
      const next = new Set(s);
      for (const id of ids) {
        if (on) next.delete(id);
        else next.add(id);
      }
      return next;
    });

  return (
    <section className="found-card">
      {head}
      {can.length > 0 && (
        <>
          <p>
            <strong><Trans>Torrents move one at a time.</Trans></strong>{" "}
            {running > 0 ? (
              <Trans>Each keeps running on {host} until its files are copied and checked here. Then it stops there, and starts here if it was running. Until the move is done, some run there and some run here.</Trans>
            ) : (
              <Trans>Each is copied from {host} and checked here, and stays stopped.</Trans>
            )}
          </p>
          <ul className="outcomes">
            {running > 0 && <li>{plural({ torrents: running }, { one: "# runs there: it will run here.", other: "# run there: they will run here." })}</li>}
            {stopped > 0 && <li>{plural({ torrents: stopped }, { one: "# is stopped there: it stays stopped here.", other: "# are stopped there: they stay stopped here." })}</li>}
            <li><Trans>Nothing is deleted on {host}, and nothing is downloaded again.</Trans></li>
          </ul>
          <label className="field">
            <span><Trans>Folder here for the files</Trans></span>
            <ServerFolderField value={to} onChange={setTo} pickerTitle={t`Folder here for the files`} />
          </label>
          <p className={short || outside ? "error-text" : "muted"}>
            {outside
              ? t`That folder is outside this space's storage roots.`
              : disk === null
                ? t`Up to ${{ size: formatBytes(bytes) }} to copy. Free space here is checked before each torrent.`
                : short
                  ? t`Up to ${{ size: formatBytes(bytes) }} to copy, and only ${{ free: formatBytes(disk.available) }} is free. Choose another folder, or fewer torrents.`
                  : t`Up to ${{ size: formatBytes(bytes) }} to copy. ${{ free: formatBytes(disk.available) }} is free, so at least ${{ left: formatBytes(disk.available - bytes) }} stays free.`}
          </p>
          <div>
            <button type="button" className="link" aria-expanded={picking} onClick={() => setPicking(!picking)}>
              {picking ? t`Hide the list` : t`Choose which torrents…`}
            </button>
          </div>
          {picking && (
            <div className="move-pick">
              <input type="search" value={name} placeholder={t`Filter by name`} aria-label={t`Filter by name`} onChange={(e) => setName(e.target.value)} />
              <div className="folder-list-actions">
                <button type="button" onClick={() => tick(listed.map((x) => x.id), true)}><Trans>Tick all shown</Trans></button>
                <button type="button" onClick={() => tick(listed.map((x) => x.id), false)}><Trans>Untick all shown</Trans></button>
              </div>
              <ul>
                {listed.map((x) => (
                  <li key={x.id}>
                    <label>
                      <input type="checkbox" checked={!left.has(x.id)} onChange={(e) => tick([x.id], e.target.checked)} /> <span dir="auto">{x.name}</span> <span className="muted">{[formatBytes(bytesToCopy([x])), x.paused && t`stopped`].filter(Boolean).join(" · ")}</span>
                    </label>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </>
      )}
      {here > 0 && <p className="muted">{plural({ torrents: here }, { one: "# is already here.", other: "# are already here." })}</p>}
      {preview.torrents.length === 0 && <p className="muted"><Trans>It has no torrents.</Trans></p>}
      {cannot.length > 0 && (
        <div className="found-card-note">
          <p>{plural({ torrents: cannot.length }, { one: "# can't move:", other: "# can't move:" })}</p>
          <SkippedList skipped={cannot} />
        </div>
      )}
      {hosts.length > 0 && (
        <div className="found-card-note">
          <p><Trans>Some are private. Many private trackers allow only the clients they approve, and some ask to be told about a new IP address. Check these first:</Trans></p>
          <p><strong>{listAnd(hosts)}</strong></p>
        </div>
      )}
      {running > 0 && <ClientLoginFields client={f.client} reach={preview.reach} draft={login} setDraft={setLogin} />}
      {error && <p className="error-text">{said(error)}</p>}
      {can.length > 0 && (
        <div className="actions">
          {blocked && <button type="button" onClick={() => setLooks((n) => n + 1)}><Trans>Check again</Trans></button>}
          <button type="button" className="primary" disabled={busy || moving || come.length === 0 || to.trim() === "" || short || outside || (blocked && loginOf(login) === null)} onClick={() => void start()}>
            {busy ? t`Starting…` : plural({ torrents: come.length }, { one: "Move # torrent here", other: "Move # torrents here" })}
          </button>
        </div>
      )}
    </section>
  );
}

/** A move: how many are where, what it does now, and what can be done about it. */
export function MoveCard({ slug, move: m, onChange, onConnected }: { slug: string | null; move: Move; onChange: () => void; onConnected: (c: MachineConnection) => void }) {
  const [list, setList] = useState(false);
  const [signIn, setSignIn] = useState<"go on" | "retry" | null>(null);
  const [clearing, setClearing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tracked = useJob(slug, m.job);
  const running = m.job !== null;
  const more = hasMore(m);
  const failed = m.torrents.filter((x) => x.state === "failed");
  const { host } = m.machine;
  // They move in this order, so the first that is left is the one being worked on.
  const now = running ? m.torrents.find((x) => x.state === "waiting" || x.state === "switching") : undefined;

  const nowAt = now ? m.torrents.indexOf(now) + 1 : 0;

  // Its progress is the job's: follow it, also when another tab started it.
  useEffect(() => {
    if (m.job === null || tracked) return;
    api.job(slug, m.job).then((j) => trackJob(slug, j), () => undefined);
  }, [m.job, tracked, slug]);

  async function run(work: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await work();
      onChange();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }

  const resume = (connection: MachineConnection) =>
    run(async () => {
      onConnected(connection);
      const retry = signIn === "retry";
      setSignIn(null);
      await api.resumeMove(m.id, { connection: connection.id, login: null, retry }, slug);
    });

  return (
    <section className="found-card">
      <div className="found-card-head">
        <strong>{running ? t`Moving from ${{ client: clientName(m.client) }} on ${host}` : more ? t`Move from ${{ client: clientName(m.client) }} on ${host}: stopped` : t`Moved from ${{ client: clientName(m.client) }} on ${host}`}</strong>
        <span className="muted"><Trans>To <code>{ph({ folder: m.destination })}</code></Trans></span>
      </div>
      <p>{countLines(m).join(" · ")}</p>
      {nowAt > 0 && <p><strong><Trans>Torrent {nowAt} of {ph({ total: m.torrents.length })}</Trans></strong></p>}
      {running && tracked && <JobProgress job={tracked.job} />}
      {running && now && (
        <p className="muted">
          {now.state === "switching"
            ? t`${{ name: now.name }} has stopped on ${host} and is starting here. The rest keep running as they were.`
            : t`${{ name: now.name }} is being copied. It stays as it is on ${host} until its files are checked here. Then it switches, and the next one starts copying.`}
        </p>
      )}
      {!running && more && <p><Trans>What was copied is kept. Sign in again to continue.</Trans></p>}
      {failed.length > 0 && <SkippedList skipped={failed.map((x) => ({ name: x.name, reason: x.stoppedThere ? t`stopped on ${host}, not started here: ${{ reason: x.reason ?? "" }}. Retry it here, or start it on ${host}.` : (x.reason ?? "") }))} />}
      {!running && !more && failed.length === 0 && <p className="muted"><Trans>The files on {host} are still there. Delete them once you are happy with the ones here.</Trans></p>}
      <div>
        <button type="button" className="link" aria-expanded={list} onClick={() => setList(!list)}>
          {list ? t`Hide the list` : t`Where is each torrent?`}
        </button>
      </div>
      {list && (
        <ul className="move-list">
          {m.torrents.map((x, i) => (
            <li key={`${i}:${x.id}`}>
              <span dir="auto">{x.name}</span> <span className="muted">{whereIs(x, host, x === now)}</span>
            </li>
          ))}
        </ul>
      )}
      {signIn && <SignIn slug={slug} known={m} onConnected={(c) => void resume(c)} onCancel={() => setSignIn(null)} />}
      {clearing && (
        <div className="found-card-note">
          <p>{more || failed.length > 0 ? t`Give up this move? ${{ left: leftText(m) }} Torrents already here stay. Unfinished copies of the rest are deleted here.` : t`Remove this from the list? Your torrents stay.`}</p>
          <div className="actions">
            <button type="button" onClick={() => setClearing(false)}><Trans>Keep it</Trans></button>
            <button type="button" className="danger" disabled={busy} onClick={() => void run(() => api.forgetMove(m.id, slug))}>{more || failed.length > 0 ? t`Give up the move` : t`Remove`}</button>
          </div>
        </div>
      )}
      {error && <p className="error-text">{said(error)}</p>}
      {!signIn && !clearing && (
        <div className="actions">
          {running ? (
            <button type="button" disabled={busy} onClick={() => void run(() => api.cancelJob(slug, m.job!))}><Trans>Stop for now</Trans></button>
          ) : (
            <>
              <button type="button" onClick={() => setClearing(true)}>{more || failed.length > 0 ? t`Give up the move…` : t`Remove from list…`}</button>
              {failed.length > 0 && <button type="button" onClick={() => setSignIn("retry")}><Trans>Retry failed…</Trans></button>}
              {more && <button type="button" className="primary" onClick={() => setSignIn("go on")}><Trans>Continue…</Trans></button>}
            </>
          )}
        </div>
      )}
    </section>
  );
}
