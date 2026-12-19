import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { ApiRequestError, api } from "../api/client";
import type { ImportOptions } from "../api/generated/ImportOptions";
import type { ClientInstall } from "../api/generated/ClientInstall";
import type { ClientKind } from "../api/generated/ClientKind";
import type { ImportPreview } from "../api/generated/ImportPreview";
import type { PathMapping } from "../api/generated/PathMapping";
import type { TakeOverReport } from "../api/generated/TakeOverReport";
import { formatBytes, formatPercent } from "../format";
import { navigate } from "../router";
import { spacesApi } from "../spaces/api";
import { loadSpaceContext, useSpaceContext } from "../spaces/context";
import { spaceHome } from "../spaces/prefix";
import { trackJob, useJob } from "../jobs";
import { ClientLoginFields, NO_LOGIN, loginOf, type LoginDraft } from "./ClientLoginFields";
import { CLIENTS, clientInfo, clientName } from "./clients";
import type { JobRef, NewSpaceSeed } from "./importDialog";
import { ImportWizardOptions } from "./ImportWizardOptions";
import { JobProgress } from "./JobProgress";
import { ServerFolderField, ServerFolderList } from "./ServerFolders";
import { Tip } from "./Tip";
import { DEFAULT_OPTIONS, NO_FILTER, importable, matches, rootsFor, validSlug, within, type WizardFilter } from "./clientImport";

/** The space to import into: one that exists (by slug), or a new one. */
type Target = { kind: "existing"; slug: string } | { kind: "new" };

const ANY = "\u0000any";

function message(err: unknown): string {
  return err instanceof ApiRequestError ? err.message : String(err);
}

/**
 * Bring in another client's torrents, from its directory on the server: choose the client, its
 * installation and the space, look at what it holds, tick what to take, import. The import
 * and the move-over run on the server as background jobs: this shows their progress, and
 * closing it leaves them running (the jobs tray keeps them in view). With `job`, it opens on
 * that job. With `newSpace` (from the space editor), it starts with that new space chosen.
 */
export function ImportWizard({
  onClose,
  job: openOn = null,
  newSpace: seed = null,
}: {
  onClose: () => void;
  job?: JobRef | null;
  newSpace?: NewSpaceSeed | null;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const ctx = useSpaceContext();
  const [client, setClient] = useState<ClientKind>(CLIENTS[0]!.kind);
  const [configDir, setConfigDir] = useState("");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  // Which path box's explanation is showing.
  const [target, setTarget] = useState<Target | null>(seed ? { kind: "new" } : null);
  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [filter, setFilter] = useState<WizardFilter>(NO_FILTER);
  const [ticked, setTicked] = useState<Set<string>>(new Set());
  const [newSlug, setNewSlug] = useState(seed?.slug ?? "");
  const [newName, setNewName] = useState(seed?.name ?? "");
  const [newRoots, setNewRoots] = useState(seed?.settings.storageRoots.join("\n") ?? "");
  // A space made by an earlier attempt that then failed to import: not made again.
  const [created, setCreated] = useState<string | null>(null);
  const [options, setOptions] = useState<ImportOptions>(DEFAULT_OPTIONS);
  const [paused, setPaused] = useState(true);
  // The client's login, when it asks for one before it stops torrents.
  const [login, setLogin] = useState<LoginDraft>(NO_LOGIN);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The import job this shows, once started (or the job it was opened on).
  const [jobRef, setJobRef] = useState<JobRef | null>(openOn);
  // The move-over job started from here.
  const [moveRef, setMoveRef] = useState<JobRef | null>(null);
  // The installations the server found; `null` until it answers (or if it can't).
  const [found, setFound] = useState<ClientInstall[] | null>(null);

  const opened = useJob(jobRef?.slug ?? null, jobRef?.id ?? null);
  const importJob = opened?.job.kind === "import" ? opened : undefined;
  const moveJob = useJob(moveRef?.slug ?? null, moveRef?.id ?? null) ?? (opened?.job.kind === "takeOver" ? opened : undefined);
  const importOutcome = importJob?.job.outcome ?? null;
  const report = importOutcome?.kind === "import" ? importOutcome.report : null;
  const moveOutcome = moveJob?.job.outcome ?? null;
  const takeOver = moveOutcome?.kind === "takeOver" ? moveOutcome.report : null;
  // Whether the import added its torrents paused (so there is something to move over).
  const addedPaused = importJob?.paused ?? paused;
  // The client the import job reads, else the one chosen here.
  const { name, closeFirst = false } = clientInfo(importJob?.job.client ?? client);
  // The space the job works in.
  const jobSlug = (importJob ?? moveJob)?.slug ?? null;

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  function findInstalls() {
    api.findClients().then(setFound, () => setFound(null));
  }
  useEffect(findInstalls, []);

  // Spaces this user may import into: the ones they administer.
  const spaces = useMemo(() => ctx?.spaces.filter((s) => s.role === "admin") ?? [], [ctx]);
  const canCreate = ctx?.serverAdmin ?? false;
  const chosen: Target = target ?? (ctx ? { kind: "existing", slug: ctx.current.slug } : { kind: "existing", slug: "" });
  // `null`: the page's own space (also when spaces couldn't be loaded).
  const chosenSlug = chosen.kind === "existing" ? (ctx && chosen.slug !== ctx.current.slug ? chosen.slug : null) : null;

  /** Pick a found installation: its folder, and its own space (made if needed). */
  function choose(f: ClientInstall) {
    setClient(f.client);
    setConfigDir(f.configDir);
    setError(null);
    // Opened for a new space: it stays the target, named after the installation if unnamed.
    if (seed && chosen.kind === "new") {
      if (newSlug === "") setNewSlug(f.suggestedSlug);
      if (newName.trim() === "") setNewName(f.name);
      return;
    }
    const existing = spaces.find((s) => s.slug === f.suggestedSlug);
    if (existing) {
      setTarget({ kind: "existing", slug: existing.slug });
    } else if (canCreate) {
      setTarget({ kind: "new" });
      setNewSlug(f.suggestedSlug);
      setNewName(f.name);
      setNewRoots("");
    }
  }

  /** Another client: the folder typed for the last one isn't this one's. */
  function pickClient(kind: ClientKind) {
    if (kind === client) return;
    setClient(kind);
    setConfigDir("");
    setError(null);
  }

  /** Back to the start, for the next installation. */
  function again() {
    setJobRef(null);
    setMoveRef(null);
    setPreview(null);
    setConfigDir("");
    setTarget(null);
    setNewSlug("");
    setNewName("");
    setNewRoots("");
    setCreated(null);
    setTicked(new Set());
    setError(null);
    findInstalls();
  }

  async function moveOver() {
    setBusy(true);
    setError(null);
    try {
      const given = loginOf(login);
      const job = await api.startTakeOver(jobSlug, given ? [{ client, configDir: configDir.trim(), login: given }] : []);
      trackJob(jobSlug, job);
      setMoveRef({ slug: jobSlug, id: job.id });
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  const pathMap = (): PathMapping[] => (from.trim() && to.trim() ? [{ from: from.trim(), to: to.trim() }] : []);

  async function look(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const p = await api.previewImport(client, { configDir: configDir.trim(), pathMap: pathMap(), newSpace: chosen.kind === "new" }, chosenSlug);
      setPreview(p);
      // One typed for another installation isn't this one's.
      setLogin(NO_LOGIN);
      setFilter(NO_FILTER);
      setOptions(DEFAULT_OPTIONS);
      setTicked(new Set(p.torrents.filter(importable).map((t) => t.id)));
      if (chosen.kind === "new") {
        if (!newSlug) setNewSlug(p.suggestedSlug);
        if (!newName) setNewName(p.suggestedSlug);
        if (!newRoots) {
          const paths = p.torrents.map((t) => t.savePath);
          if (p.downloadLocation) paths.push(p.downloadLocation);
          setNewRoots(rootsFor(paths).join("\n"));
        }
      }
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  const shown = useMemo(() => preview?.torrents.filter((t) => matches(t, filter)) ?? [], [preview, filter]);
  const shownImportable = shown.filter(importable);
  const allShownTicked = shownImportable.length > 0 && shownImportable.every((t) => ticked.has(t.id));
  const tickedTorrents = preview?.torrents.filter((t) => ticked.has(t.id)) ?? [];
  const tickedSize = tickedTorrents.reduce((n, t) => n + t.size, 0);

  function tick(id: string, on: boolean) {
    setTicked((s) => {
      const next = new Set(s);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  function tickShown(on: boolean) {
    setTicked((s) => {
      const next = new Set(s);
      for (const t of shownImportable) {
        if (on) next.add(t.id);
        else next.delete(t.id);
      }
      return next;
    });
  }

  const newSpaceProblem =
    chosen.kind !== "new" || created
      ? null
      : !validSlug(newSlug)
        ? "The space's short name takes lowercase letters, digits and hyphens."
        : newName.trim() === ""
          ? "The space needs a name."
          : null;

  async function runImport() {
    if (!preview) return;
    setBusy(true);
    setError(null);
    try {
      let slug = chosenSlug;
      if (chosen.kind === "new") {
        slug = created;
        if (slug === null) {
          const roots = newRoots
            .split(/\r?\n/)
            .map((l) => l.trim())
            .filter((l) => l !== "");
          const download = preview.downloadLocation;
          const space = await spacesApi.create({
            slug: newSlug,
            name: newName.trim(),
            description: seed?.description || `Imported from ${name} (${configDir.trim()})`,
            settings: {
              folderRules: [],
              matchRules: { trackers: [], keywords: [], fileTypes: [], defaultLabel: null },
              downloadRate: 0,
              uploadRate: 0,
              maxConnections: 0,
              maxActive: 0,
              maxActiveDownloads: 0,
              maxActiveSeeds: 0,
              // What the space editor had, when it opened this.
              ...seed?.settings,
              storageRoots: roots,
              downloadDir: seed?.settings.downloadDir ?? (download !== null && within(download, roots) ? download : null),
            },
          });
          slug = space.slug;
          setCreated(slug);
          await loadSpaceContext();
        }
      }
      const filter = { labels: [], excludeLabels: [], trackers: [], savePaths: [], complete: null, paused: null, name: null, ids: [...ticked] };
      // Name the space even when it's the page's, so the job stays tied to it if the page moves on.
      const where = slug ?? ctx?.current.slug ?? null;
      const job = await api.startImport(client, { configDir: configDir.trim(), pathMap: pathMap(), paused, filter, options, login: paused ? null : loginOf(login) }, where);
      trackJob(where, job, { paused });
      setJobRef({ slug: where, id: job.id });
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  // Where the imported torrents ended up, when that isn't this page's space.
  const elsewhere = jobSlug !== null && jobSlug !== (ctx?.current.slug ?? null) ? jobSlug : null;
  const importFailed = importOutcome?.kind === "failed" ? importOutcome.message : null;
  const moveFailed = moveOutcome?.kind === "failed" ? moveOutcome.message : null;
  const moving = moveJob !== undefined && moveOutcome === null;
  // Torrents imported paused that a move-over can still take: all of them, then those the last one left.
  const toMove = !addedPaused || moving ? 0 : (takeOver?.skipped.length ?? report?.imported.length ?? 0);

  return (
    <dialog ref={dialog} className="dialog wide" onClose={onClose} aria-labelledby="import-title">
      <h2 id="import-title">{importJob || preview ? `Import from ${name}` : "Import from another client"}</h2>
      {(importJob && !report) || (moveJob && !importJob) ? (
        // Running, failed, or a move-over opened from the jobs tray.
        <JobView
          title={importJob ? "Importing" : "Moving torrents over"}
          running={importJob ? importOutcome === null : moving}
          failed={importJob ? importFailed : moveFailed}
          progress={importJob ? <JobProgress job={importJob.job} /> : moveJob ? <JobProgress job={moveJob.job} /> : null}
          done={takeOver && <TakeOverResult report={takeOver} />}
          onClose={onClose}
        />
      ) : report ? (
        <>
          <p>
            Imported {report.imported.length} torrent{report.imported.length === 1 ? "" : "s"}
            {report.skipped.length > 0 && `, skipped ${report.skipped.length}`}
            {report.notSelected > 0 && `, left out ${report.notSelected}`}.
          </p>
          {report.skipped.length > 0 && (
            <ul className="outcomes">
              {report.skipped.map((s) => (
                <li key={s.name}>
                  {s.name}: <span className="muted">{s.reason}</span>
                </li>
              ))}
            </ul>
          )}
          {report.warnings.length > 0 && (
            <ul className="outcomes muted">
              {report.warnings.map((w) => (
                <li key={w}>{w}</li>
              ))}
            </ul>
          )}
          {toMove > 0 && !moveJob && (
            <p className="hint">
              They are paused here, and {name} still has them.{" "}
              {closeFirst
                ? `Close ${name}, then move them over: apitorrent checks that it isn't running, then starts them here.`
                : `Move them over now: apitorrent pauses each one in ${name}, waits until it has stopped, then starts it here.`}{" "}
              Or do it later, from Settings → Import, or by resuming one torrent at a time.
            </p>
          )}
          {moveJob && moveOutcome === null && <JobProgress job={moveJob.job} />}
          {takeOver && <TakeOverResult report={takeOver} />}
          {moveFailed && <p className="error-text">{moveFailed}</p>}
          {toMove > 0 && preview && <ClientLoginFields client={client} reach={preview.reach} draft={login} setDraft={setLogin} />}
          {error && <p className="error-text">{error}</p>}
          <div className="actions">
            {toMove > 0 && (
              <button type="button" className="actions-start" disabled={busy} onClick={() => void moveOver()}>
                {busy ? "Starting…" : `Move ${toMove} over from ${name} now`}
              </button>
            )}
            {found !== null && found.length > 1 && (
              <button type="button" disabled={busy} onClick={again}>
                Import another installation
              </button>
            )}
            {elsewhere && (
              <button
                type="button"
                onClick={() => {
                  onClose();
                  navigate(spaceHome(elsewhere));
                }}
              >
                Open space {elsewhere}
              </button>
            )}
            <button type="button" className="primary" onClick={onClose}>
              {moving ? "Keep working" : "Done"}
            </button>
          </div>
        </>
      ) : !preview ? (
        <form onSubmit={look}>
          <p className="hint muted">
            Torrents keep their files where {name} left them, with their progress, labels, queue order and totals. Nothing is downloaded again.{" "}
            {closeFirst
              ? `A torrent starts here only once ${name} is closed, so only one client runs it at a time.`
              : `${name} can keep running: a torrent starts here only once it is paused there (the import does that for the ones it starts), so only one client runs it at a time.`}{" "}
            Each installation can go into a space of its own.
          </p>
          {found !== null && found.length > 0 && (
            <fieldset className="found-clients">
              <legend>Found on this server</legend>
              {found.map((f) => {
                const picked = client === f.client && configDir.trim() === f.configDir;
                return (
                  <button
                    key={`${f.client}:${f.configDir}`}
                    type="button"
                    className={picked ? "found-item picked" : "found-item"}
                    aria-pressed={picked}
                    disabled={f.problem !== null}
                    onClick={() => choose(f)}
                  >
                    <strong>{f.name}</strong>
                    <span className="muted">
                      {clientName(f.client)} ·{" "}
                      {f.torrents === null ? "" : `${f.torrents} torrent${f.torrents === 1 ? "" : "s"} · `}
                      {f.running ? "running" : "not running"}
                      {f.controlPort !== null && `, control port ${f.controlPort}`}
                      {f.importedHere > 0 && ` · ${f.importedHere} imported into this space`}
                      {f.importedElsewhere > 0 && ` · ${f.importedElsewhere} imported into other spaces`}
                    </span>
                    <code>{f.configDir}</code>
                    {f.problem && <span className="error-text">{f.problem}</span>}
                  </button>
                );
              })}
            </fieldset>
          )}
          {CLIENTS.length > 1 && (
            <div className="field">
              <span id="import-client">Client</span>
              <div className="segmented" role="radiogroup" aria-labelledby="import-client">
                {CLIENTS.map((c) => (
                  <button key={c.kind} type="button" role="radio" aria-checked={client === c.kind} onClick={() => pickClient(c.kind)}>
                    {c.name}
                  </button>
                ))}
              </div>
            </div>
          )}
          <label className="field">
            <span>{name}&apos;s config directory, on the machine running apitorrent</span>
            {canCreate ? (
              <ServerFolderField
                value={configDir}
                required
                placeholder={clientInfo(client).usualPlace}
                pickerTitle={`${name}'s config directory`}
                onChange={setConfigDir}
              />
            ) : (
              <input value={configDir} required placeholder={clientInfo(client).usualPlace} onChange={(e) => setConfigDir(e.target.value)} />
            )}
          </label>
          <div className="field-row">
            <label className="field grow">
              <span>
                {name} saved under (optional){" "}
                <Tip label={`What is "${name} saved under"?`}>
                  Only needed when apitorrent finds the files at a different path than {name} saved them to: it ran on another machine or in a container, or the disk
                  is mounted somewhere else now. Enter the start of the path as {name} knew it, such as <code>/srv/torrents</code>. When apitorrent runs on the same
                  machine as {name}, leave both boxes empty.
                </Tip>
              </span>
              <input value={from} placeholder="/srv/torrents" onChange={(e) => setFrom(e.target.value)} />
            </label>
            <label className="field grow">
              <span>
                which is now{" "}
                <Tip label='What is "which is now"?'>
                  The same folder, as apitorrent sees it now. Every save path that starts with the first box starts with this instead:{" "}
                  <code>/srv/torrents/tv</code> becomes <code>D:\torrents\tv</code>. The files themselves aren&apos;t moved.
                </Tip>
              </span>
              <input value={to} placeholder="D:\torrents" onChange={(e) => setTo(e.target.value)} />
            </label>
          </div>
          {(spaces.length > 1 || canCreate) && (
            <label className="field">
              <span>Into the space</span>
              <select
                value={chosen.kind === "new" ? "" : chosen.slug}
                onChange={(e) => setTarget(e.target.value === "" ? { kind: "new" } : { kind: "existing", slug: e.target.value })}
              >
                {spaces.map((s) => (
                  <option key={s.slug} value={s.slug}>
                    {s.name} ({s.slug})
                  </option>
                ))}
                {canCreate && <option value="">A new space…</option>}
              </select>
            </label>
          )}
          {error && <p className="error-text">{error}</p>}
          <div className="actions">
            <button type="button" onClick={onClose}>
              Cancel
            </button>
            <button type="submit" className="primary" disabled={busy || configDir.trim() === ""}>
              {busy ? "Reading…" : "Next"}
            </button>
          </div>
        </form>
      ) : (
        <div>
          <p className="hint muted">
            {preview.torrents.length} torrent{preview.torrents.length === 1 ? "" : "s"} in {configDir.trim()}.{" "}
            {preview.torrents.some((t) => !importable(t)) && "Ones already in the space, or that can't be imported, can't be ticked."}
          </p>
          {preview.warnings.length > 0 && (
            <ul className="outcomes muted">
              {preview.warnings.map((w) => (
                <li key={w}>{w}</li>
              ))}
            </ul>
          )}
          <div className="field-row">
            <label className="field grow">
              <span>Label</span>
              <select
                value={filter.labels.length === 0 ? ANY : filter.labels[0]}
                onChange={(e) => setFilter({ ...filter, labels: e.target.value === ANY ? [] : [e.target.value] })}
              >
                <option value={ANY}>Any</option>
                <option value="">No label</option>
                {preview.labels.map((l) => (
                  <option key={l} value={l}>
                    {l}
                  </option>
                ))}
              </select>
            </label>
            <label className="field grow">
              <span>Tracker</span>
              <select value={filter.tracker} onChange={(e) => setFilter({ ...filter, tracker: e.target.value })}>
                <option value="">Any</option>
                {preview.trackers.map((h) => (
                  <option key={h} value={h}>
                    {h}
                  </option>
                ))}
              </select>
            </label>
            <label className="field grow">
              <span>Done</span>
              <select value={filter.state} onChange={(e) => setFilter({ ...filter, state: e.target.value as WizardFilter["state"] })}>
                <option value="any">Any</option>
                <option value="complete">Complete</option>
                <option value="incomplete">Incomplete</option>
              </select>
            </label>
            <label className="field grow">
              <span>In {name}</span>
              <select value={filter.there} onChange={(e) => setFilter({ ...filter, there: e.target.value as WizardFilter["there"] })}>
                <option value="any">Any</option>
                <option value="running">Running</option>
                <option value="paused">Paused</option>
              </select>
            </label>
          </div>
          <label className="field">
            <span>Name contains</span>
            <input value={filter.name} onChange={(e) => setFilter({ ...filter, name: e.target.value })} />
          </label>
          <div className="import-list">
            <table className="files">
              <thead>
                <tr>
                  <th className="import-tick">
                    <input
                      type="checkbox"
                      aria-label="Tick every torrent shown"
                      checked={allShownTicked}
                      disabled={shownImportable.length === 0}
                      onChange={(e) => tickShown(e.target.checked)}
                    />
                  </th>
                  <th>Name</th>
                  <th>Label</th>
                  <th>Size</th>
                  <th>Done</th>
                </tr>
              </thead>
              <tbody>
                {shown.map((t) => {
                  const why = t.present ? "Already in the space" : t.problem;
                  return (
                    <tr key={t.id} className={why ? "muted" : undefined}>
                      <td className="import-tick">
                        <input
                          type="checkbox"
                          aria-label={`Import ${t.name}`}
                          checked={ticked.has(t.id)}
                          disabled={why !== null}
                          onChange={(e) => tick(t.id, e.target.checked)}
                        />
                      </td>
                      <td>
                        <div className="import-name-row">
                          <span className="import-name">{t.name}</span>
                          <Tip label={`Where ${t.name} is`}>
                            <code>{t.savePath}</code>
                            {t.trackers.length > 0 && <> · {t.trackers.join(", ")}</>}
                          </Tip>
                        </div>
                        {t.leftover && (
                          <div className="import-why">
                            <span className="chip chip-leftover">Not in {name}&apos;s list</span>{" "}
                            <Tip label="What is a leftover .torrent file?">
                              Only its .torrent file is in {name}&apos;s folder: {name} doesn&apos;t list it and never ran it. It comes over paused, dated when that file
                              was written, and marked as a leftover.
                            </Tip>
                          </div>
                        )}
                        {why && <div className="import-why">{why}</div>}
                      </td>
                      <td>{t.label ?? ""}</td>
                      <td>{formatBytes(t.size)}</td>
                      <td>
                        {t.progress === null ? "?" : formatPercent(t.progress)}
                        {t.paused && " (paused)"}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            {shown.length === 0 && <p className="muted">No torrent matches.</p>}
          </div>
          {chosen.kind === "new" && !created && (
            <fieldset className="settings-section">
              <legend>The new space</legend>
              <div className="field-row">
                <label className="field grow">
                  <span>Name</span>
                  <input value={newName} onChange={(e) => setNewName(e.target.value)} />
                </label>
                <label className="field grow">
                  <span>Short name (in its address)</span>
                  <input value={newSlug} onChange={(e) => setNewSlug(e.target.value.toLowerCase())} />
                </label>
              </div>
              <label className="field">
                <span>Storage roots, one per line: the space may save only in these. Empty: anywhere.</span>
                <ServerFolderList rows={3} value={newRoots} onChange={setNewRoots} pickerTitle="A storage root for the new space" />
              </label>
            </fieldset>
          )}
          <ImportWizardOptions
            client={name}
            closeFirst={closeFirst}
            preview={preview}
            ticked={tickedTorrents}
            options={options}
            setOptions={setOptions}
            defaultSpace={chosen.kind === "existing" && chosen.slug === "default"}
            paused={paused}
            setPaused={setPaused}
          />
          {!paused && tickedTorrents.some((t) => !t.paused) && (
            <ClientLoginFields client={client} reach={preview.reach} draft={login} setDraft={setLogin} />
          )}
          {newSpaceProblem && <p className="error-text">{newSpaceProblem}</p>}
          {error && <p className="error-text">{error}</p>}
          <div className="actions">
            <button type="button" className="actions-start" disabled={busy || created !== null} onClick={() => setPreview(null)}>
              Back
            </button>
            <button type="button" onClick={onClose}>
              Cancel
            </button>
            <button type="button" className="primary" disabled={busy || ticked.size === 0 || newSpaceProblem !== null} onClick={() => void runImport()}>
              {busy ? "Starting…" : `Import ${ticked.size} (${formatBytes(tickedSize)})`}
            </button>
          </div>
        </div>
      )}
    </dialog>
  );
}

/** A background job in the dialog: its progress while it runs (closing leaves it running), then how it ended. */
function JobView({
  title,
  running,
  failed,
  progress,
  done,
  onClose,
}: {
  title: string;
  running: boolean;
  failed: string | null;
  progress: ReactNode;
  done: ReactNode;
  onClose: () => void;
}) {
  return (
    <>
      <p>{title}</p>
      {running && progress}
      {running && <p className="hint muted">This runs on the server: close this and keep working. Its progress stays in the corner of the page.</p>}
      {failed && <p className="error-text">{failed}</p>}
      {!running && done}
      <div className="actions">
        <button type="button" className="primary" onClick={onClose}>
          {running ? "Keep working" : "Done"}
        </button>
      </div>
    </>
  );
}

function TakeOverResult({ report }: { report: TakeOverReport }) {
  return (
    <>
      <p className={report.skipped.length > 0 ? "error-text" : "ok-text"}>
        Moved over {report.takenOver} torrent{report.takenOver === 1 ? "" : "s"}: running here now, and not where they came from.
        {report.skipped.length > 0 && ` ${report.skipped.length} stayed paused:`}
      </p>
      {report.skipped.length > 0 && (
        <ul className="outcomes">
          {report.skipped.map((s) => (
            <li key={s.name}>
              {s.name}: <span className="muted">{s.reason}</span>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
