import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { said } from "../i18n/said";
import { isolate } from "../i18n/direction";
import { ApiRequestError, api } from "../api/client";
import type { ImportOptions } from "../api/generated/ImportOptions";
import type { ClientInstall } from "../api/generated/ClientInstall";
import type { ClientKind } from "../api/generated/ClientKind";
import type { ImportPreview } from "../api/generated/ImportPreview";
import type { PathMapping } from "../api/generated/PathMapping";
import type { TakeOverReport } from "../api/generated/TakeOverReport";
import { formatBytes, formatPercent } from "../format";
import { navigateIn } from "../router";
import { spacesApi } from "../spaces/api";
import { loadSpaceContext, useSpaceContext } from "../spaces/context";
import { trackJob, useJob } from "../jobs";
import { ClientLoginFields, NO_LOGIN, loginOf, type LoginDraft } from "./ClientLoginFields";
import { CLIENTS, clientInfo, clientName, leftStopped } from "./clients";
import type { ImportPick, JobRef, NewSpaceSeed } from "./importDialog";
import { ImportWizardOptions, type Follow } from "./ImportWizardOptions";
import { JobProgress } from "./JobProgress";
import { ownSpace } from "./oneClick";
import { SkippedList } from "./SkippedList";
import { TakeOverList } from "./TakeOverSection";
import { ServerFolderField, ServerFolderList } from "./ServerFolders";
import { Tip } from "./Tip";
import { DEFAULT_OPTIONS, NO_FILTER, importable, matches, newSpaceFor, rootsOf, validSlug, type WizardFilter } from "./clientImport";

/** The space to import into: one that exists (by slug), or a new one. */
type Target = { kind: "existing"; slug: string } | { kind: "new" };

const ANY = "\u0000any";

const NO_FOLLOW: Follow = { on: false, takeOver: false };

function message(err: unknown): string {
  return err instanceof ApiRequestError ? err.message : String(err);
}

/**
 * Bring in another client's torrents, from its directory on the server: choose the client, its
 * installation and the space, look at what it holds, tick what to take, import. The import
 * and the move-over run on the server as background jobs: this shows their progress, and
 * closing it leaves them running (the jobs tray keeps them in view). With `job`, it opens on
 * that job. With `newSpace` (from the space editor), it starts with that new space chosen. With
 * `pick` (from a found client's card), it starts with that installation and space.
 */
export function ImportWizard({
  onClose,
  job: openOn = null,
  newSpace: seed = null,
  pick = null,
}: {
  onClose: () => void;
  job?: JobRef | null;
  newSpace?: NewSpaceSeed | null;
  pick?: ImportPick | null;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const ctx = useSpaceContext();
  const [client, setClient] = useState<ClientKind>(pick?.client ?? CLIENTS[0]!.kind);
  const [configDir, setConfigDir] = useState(pick?.configDir ?? "");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  // Which path box's explanation is showing.
  const picked = pick?.place ?? null;
  const [target, setTarget] = useState<Target | null>(
    seed || picked?.kind === "new" ? { kind: "new" } : picked && picked.slug !== null ? { kind: "existing", slug: picked.slug } : null,
  );
  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [filter, setFilter] = useState<WizardFilter>(NO_FILTER);
  const [ticked, setTicked] = useState<Set<string>>(new Set());
  const [newSlug, setNewSlug] = useState(seed?.slug || (picked?.kind === "new" ? picked.slug : ""));
  const [newName, setNewName] = useState(seed?.name || (picked?.kind === "new" ? picked.name : ""));
  const [newRoots, setNewRoots] = useState(seed?.settings.storageRoots.join("\n") ?? "");
  // A space made by an earlier attempt that then failed to import: not made again.
  const [created, setCreated] = useState<string | null>(null);
  const [options, setOptions] = useState<ImportOptions>(DEFAULT_OPTIONS);
  const [paused, setPaused] = useState(true);
  const [follow, setFollow] = useState<Follow>(NO_FOLLOW);
  // Going on importing was started, with nothing to import now.
  const [following, setFollowing] = useState(false);
  // The client's login, when it asks for one before it stops torrents.
  const [login, setLogin] = useState<LoginDraft>(NO_LOGIN);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The import job this shows, once started (or the job it was opened on).
  const [jobRef, setJobRef] = useState<JobRef | null>(openOn);
  // The installations the server found; `null` until it answers (or if it can't).
  const [found, setFound] = useState<ClientInstall[] | null>(null);

  const opened = useJob(jobRef?.slug ?? null, jobRef?.id ?? null);
  const importJob = opened?.job.kind === "import" ? opened : undefined;
  const moveJob = opened?.job.kind === "takeOver" ? opened : undefined;
  const importOutcome = importJob?.job.outcome ?? null;
  const report = importOutcome?.kind === "import" ? importOutcome.report : null;
  const moveOutcome = moveJob?.job.outcome ?? null;
  const takeOver = moveOutcome?.kind === "takeOver" ? moveOutcome.report : null;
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
    const own = ownSpace(f, found ?? []);
    setClient(f.client);
    setConfigDir(f.configDir);
    setError(null);
    // Opened for a new space: it stays the target, named after the installation if unnamed.
    if (seed && chosen.kind === "new") {
      if (newSlug === "") setNewSlug(own.slug);
      if (newName.trim() === "") setNewName(own.name);
      return;
    }
    const existing = spaces.find((s) => s.slug === own.slug);
    if (existing) {
      setTarget({ kind: "existing", slug: existing.slug });
    } else if (canCreate) {
      setTarget({ kind: "new" });
      setNewSlug(own.slug);
      setNewName(own.name);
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
    setPreview(null);
    setConfigDir("");
    setTarget(null);
    setNewSlug("");
    setNewName("");
    setNewRoots("");
    setCreated(null);
    setTicked(new Set());
    setFollow(NO_FOLLOW);
    setError(null);
    findInstalls();
  }

  const pathMap = (): PathMapping[] => (from.trim() && to.trim() ? [{ from: from.trim(), to: to.trim() }] : []);

  async function look(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const p = await api.previewImport(client, { configDir: configDir.trim(), pathMap: pathMap(), newSpace: chosen.kind === "new", connection: null }, chosenSlug);
      setPreview(p);
      // One typed for another installation isn't this one's.
      setLogin(NO_LOGIN);
      setFilter(NO_FILTER);
      setOptions(DEFAULT_OPTIONS);
      setFollow(NO_FOLLOW);
      // One whose files weren't found would download them again: only if it's ticked by hand.
      setTicked(new Set(p.torrents.filter((t) => importable(t) && t.filesProblem === null).map((t) => t.id)));
      if (chosen.kind === "new") {
        if (!newSlug) setNewSlug(p.suggestedSlug);
        if (!newName) setNewName(p.suggestedSlug);
        if (!newRoots) setNewRoots(rootsOf(p).join("\n"));
      }
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  const shown = useMemo(() => preview?.torrents.filter((t) => matches(t, filter)) ?? [], [preview, filter]);
  const shownImportable = shown.filter(importable);
  const anyTags = preview?.torrents.some((t) => t.tags.length > 0) ?? false;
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
        ? tr`The space's short name takes lowercase letters, digits, and hyphens.`
        : newName.trim() === ""
          ? tr`The space needs a name.`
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
          const { downloadLocation } = preview;
          const space = await spacesApi.create(
            newSpaceFor({ client: name, configDir: configDir.trim(), slug: newSlug, name: newName.trim(), roots, downloadLocation }, seed),
          );
          slug = space.slug;
          setCreated(slug);
          await loadSpaceContext();
        }
      }
      const filter = { labels: [], excludeLabels: [], trackers: [], savePaths: [], complete: null, paused: null, name: null, ids: [...ticked] };
      // Name the space even when it's the page's, so the job stays tied to it if the page moves on.
      const where = slug ?? ctx?.current.slug ?? null;
      // No ids would mean every torrent.
      if (ticked.size > 0) {
        const job = await api.startImport(client, { configDir: configDir.trim(), pathMap: pathMap(), paused, filter, options, login: paused ? null : loginOf(login), takeOver: false }, where);
        trackJob(where, job);
        setJobRef({ slug: where, id: job.id });
      }
      if (follow.on) {
        const leaveOut = preview.torrents.filter((t) => !ticked.has(t.id)).map((t) => t.id);
        await api.followClient({ client, configDir: configDir.trim(), pathMap: pathMap(), options, takeOver: follow.takeOver, leaveOut }, where);
        if (ticked.size === 0) setFollowing(true);
      }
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

  return (
    <dialog ref={dialog} className="dialog wide" onClose={onClose} aria-labelledby="import-title">
      <h2 id="import-title">{importJob || preview ? tr`Import from ${name}` : tr`Import from another client`}</h2>
      {(importJob && !report) || (moveJob && !importJob) ? (
        // Running, failed, or a take-over opened from the jobs tray.
        <JobView
          title={importJob ? tr`Importing` : tr`Taking torrents over`}
          running={importJob ? importOutcome === null : moving}
          failed={importJob ? importFailed : moveFailed}
          progress={importJob ? <JobProgress job={importJob.job} /> : moveJob ? <JobProgress job={moveJob.job} /> : null}
          done={takeOver && <TakeOverResult report={takeOver} />}
          error={error}
          // What was written before it failed stays, and is left alone the next time.
          note={importFailed !== null ? tr`Torrents already brought over are kept. It is safe to try again: anything already here stays as it is.` : null}
          onClose={onClose}
        />
      ) : report ? (
        <>
          <p>
            {[
              plural({ count: report.imported.length }, { one: "Imported # torrent", other: "Imported # torrents" }),
              report.skipped.length > 0 && tr`skipped ${{ count: report.skipped.length }}`,
              report.notSelected > 0 && tr`left out ${{ count: report.notSelected }}`,
            ]
              .filter(Boolean)
              .join(", ")}
            .
          </p>
          <SkippedList skipped={report.skipped} />
          {report.warnings.length > 0 && (
            <ul className="outcomes muted">
              {report.warnings.map((w) => (
                <li key={w}>{w}</li>
              ))}
            </ul>
          )}
          {report.takeOver && <TakeOverResult report={report.takeOver} />}
          <TakeOverList
            slug={jobSlug}
            hint={
              <p className="hint">
                <Trans>These stay paused here until they have stopped in {name}.</Trans>{" "}
                {closeFirst
                  ? tr`Close ${name}, then take them over. apitorrent checks that ${name} is closed, then starts the torrents that were running there. Torrents already stopped there stay paused here.`
                  : tr`When you take them over, apitorrent pauses each running torrent in ${name}, waits until it has stopped, then starts it here. Torrents already stopped there stay paused here.`}{" "}
                <Trans>Or do it later, from Settings → Import, or by resuming one torrent at a time.</Trans>
              </p>
            }
          />
          {error && <p className="error-text">{said(error)}</p>}
          <div className="actions">
            {found !== null && found.length > 1 && (
              <button type="button" disabled={busy} onClick={again}>
                <Trans>Import another installation</Trans>
              </button>
            )}
            {elsewhere && (
              <button
                type="button"
                onClick={() => {
                  onClose();
                  navigateIn(elsewhere, "/");
                }}
              >
                <Trans>Open space {elsewhere}</Trans>
              </button>
            )}
            <button type="button" className="primary" onClick={onClose}>
              <Trans>Done</Trans>
            </button>
          </div>
        </>
      ) : following ? (
        <>
          <p>
            <Trans>apitorrent will now import new torrents added to {name}. Check the status or stop importing under Settings → Import.</Trans>
          </p>
          <div className="actions">
            <button type="button" className="primary" onClick={onClose}>
              <Trans>Done</Trans>
            </button>
          </div>
        </>
      ) : !preview ? (
        <form onSubmit={look}>
          <p className="hint muted">
            <Trans>Torrents keep their files where {name} left them, with their progress, labels, tags, queue order, and totals. Nothing is downloaded again.</Trans>{" "}
            {closeFirst
              ? tr`A torrent starts here only once ${name} is closed, so only one client runs it at a time.`
              : tr`${name} can keep running: a torrent starts here only once it is paused there (the import does that for the ones it starts), so only one client runs it at a time.`}{" "}
            <Trans>Each installation can go into a space of its own.</Trans>
          </p>
          {found !== null && found.length > 0 && (
            <fieldset className="found-clients">
              <legend><Trans>Found on this server</Trans></legend>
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
                    <strong dir="auto">{f.name}</strong>
                    <span className="muted">
                      {clientName(f.client)} ·{" "}
                      {f.torrents === null ? "" : `${plural({ torrents: f.torrents }, { one: "# torrent", other: "# torrents" })} · `}
                      {f.running ? tr`running` : tr`not running`}
                      {f.controlPort !== null && `, ${tr`control port ${{ port: f.controlPort }}`}`}
                      {f.importedHere > 0 && ` · ${tr`${{ count: f.importedHere }} imported into this space`}`}
                      {f.importedElsewhere > 0 && ` · ${tr`${{ count: f.importedElsewhere }} imported into other spaces`}`}
                    </span>
                    <code>{f.configDir}</code>
                    {f.problem && <span className="error-text">{said(f.problem)}</span>}
                  </button>
                );
              })}
            </fieldset>
          )}
          {CLIENTS.length > 1 && (
            <div className="field">
              <span id="import-client"><Trans>Client</Trans></span>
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
            <span><Trans>{name}&apos;s config directory, on the machine running apitorrent</Trans></span>
            {canCreate ? (
              <ServerFolderField
                value={configDir}
                required
                placeholder={clientInfo(client).usualPlace}
                pickerTitle={tr`${name}'s config directory`}
                onChange={setConfigDir}
              />
            ) : (
              <input value={configDir} required placeholder={clientInfo(client).usualPlace} onChange={(e) => setConfigDir(e.target.value)} />
            )}
          </label>
          <div className="field-row">
            <label className="field grow">
              <span>
                <Trans>{name} saved under (optional)</Trans>{" "}
                <Tip label={tr`What is "${name} saved under"?`}>
                  <Trans>
                    Only needed when apitorrent finds the files at a different path than {name} saved them to: it ran on another machine or in a container, or the disk
                    is mounted somewhere else now. Enter the start of the path as {name} knew it, such as <code>/srv/torrents</code>. When apitorrent runs on the same
                    machine as {name}, leave both boxes empty.
                  </Trans>
                </Tip>
              </span>
              <input value={from} placeholder="/srv/torrents" onChange={(e) => setFrom(e.target.value)} />
            </label>
            <label className="field grow">
              <span>
                <Trans>Which is now</Trans>{" "}
                <Tip label={tr`What is "Which is now"?`}>
                  <Trans>
                    The same folder, as apitorrent sees it now. Every save path that starts with the first box starts with this instead:{" "}
                    <code>/srv/torrents/tv</code> becomes <code>D:\torrents\tv</code>. The files themselves aren&apos;t moved.
                  </Trans>
                </Tip>
              </span>
              <input value={to} placeholder="D:\torrents" onChange={(e) => setTo(e.target.value)} />
            </label>
          </div>
          {(spaces.length > 1 || canCreate) && (
            <label className="field">
              <span><Trans>Into the space</Trans></span>
              <select
                value={chosen.kind === "new" ? "" : chosen.slug}
                onChange={(e) => setTarget(e.target.value === "" ? { kind: "new" } : { kind: "existing", slug: e.target.value })}
              >
                {spaces.map((s) => (
                  <option key={s.slug} value={s.slug}>
                    {isolate(s.name)} ({s.slug})
                  </option>
                ))}
                {canCreate && <option value=""><Trans>A new space…</Trans></option>}
              </select>
            </label>
          )}
          {error && <p className="error-text">{said(error)}</p>}
          <div className="actions">
            <button type="button" onClick={onClose}>
              <Trans>Cancel</Trans>
            </button>
            <button type="submit" className="primary" disabled={busy || configDir.trim() === ""}>
              {busy ? tr`Reading…` : tr`Next`}
            </button>
          </div>
        </form>
      ) : (
        <div>
          <p className="hint muted">
            {plural({ count: preview.torrents.length }, { one: `# torrent in ${{ folder: configDir.trim() }}.`, other: `# torrents in ${{ folder: configDir.trim() }}.` })}{" "}
            {preview.torrents.some((t) => !importable(t)) && tr`Ones already in the space, or that can't be imported, can't be ticked.`}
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
              <span><Trans>Label</Trans></span>
              <select
                value={filter.labels.length === 0 ? ANY : filter.labels[0]}
                onChange={(e) => setFilter({ ...filter, labels: e.target.value === ANY ? [] : [e.target.value] })}
              >
                <option value={ANY}><Trans>Any</Trans></option>
                <option value=""><Trans>No label</Trans></option>
                {preview.labels.map((l) => (
                  <option key={l} value={l}>
                    {l}
                  </option>
                ))}
              </select>
            </label>
            <label className="field grow">
              <span><Trans>Tracker</Trans></span>
              <select value={filter.tracker} onChange={(e) => setFilter({ ...filter, tracker: e.target.value })}>
                <option value=""><Trans>Any</Trans></option>
                {preview.trackers.map((h) => (
                  <option key={h} value={h}>
                    {h}
                  </option>
                ))}
              </select>
            </label>
            <label className="field grow">
              <span><Trans context="how much of a torrent is there">Done</Trans></span>
              <select value={filter.state} onChange={(e) => setFilter({ ...filter, state: e.target.value as WizardFilter["state"] })}>
                <option value="any"><Trans>Any</Trans></option>
                <option value="complete"><Trans>Complete</Trans></option>
                <option value="incomplete"><Trans>Incomplete</Trans></option>
              </select>
            </label>
            <label className="field grow">
              <span><Trans>In {name}</Trans></span>
              <select value={filter.there} onChange={(e) => setFilter({ ...filter, there: e.target.value as WizardFilter["there"] })}>
                <option value="any"><Trans>Any</Trans></option>
                <option value="running"><Trans>Running</Trans></option>
                <option value="paused"><Trans>Paused</Trans></option>
              </select>
            </label>
          </div>
          <label className="field">
            <span><Trans>Name contains</Trans></span>
            <input value={filter.name} onChange={(e) => setFilter({ ...filter, name: e.target.value })} />
          </label>
          <div className="import-list">
            <table className="files">
              <thead>
                <tr>
                  <th className="import-tick">
                    <input
                      type="checkbox"
                      aria-label={tr`Tick every torrent shown`}
                      checked={allShownTicked}
                      disabled={shownImportable.length === 0}
                      onChange={(e) => tickShown(e.target.checked)}
                    />
                  </th>
                  <th><Trans>Name</Trans></th>
                  <th><Trans>Label</Trans></th>
                  {anyTags && <th><Trans>Tags</Trans></th>}
                  <th><Trans>Size</Trans></th>
                  <th><Trans context="how much of a torrent is there">Done</Trans></th>
                </tr>
              </thead>
              <tbody>
                {shown.map((t) => {
                  const why = t.present ? tr`Already in the space` : t.problem;
                  return (
                    <tr key={t.id} className={why ? "muted" : undefined}>
                      <td className="import-tick">
                        <input
                          type="checkbox"
                          aria-label={tr`Import ${{ name: t.name }}`}
                          checked={ticked.has(t.id)}
                          disabled={why !== null}
                          onChange={(e) => tick(t.id, e.target.checked)}
                        />
                      </td>
                      <td>
                        <div className="import-name-row">
                          <span className="import-name" dir="auto">{t.name}</span>
                          <Tip label={tr`Where ${{ name: t.name }} is`}>
                            <code>{t.savePath}</code>
                            {t.trackers.length > 0 && <> · {t.trackers.join(", ")}</>}
                          </Tip>
                        </div>
                        {t.leftover && (
                          <div className="import-why">
                            <span className="chip chip-leftover"><Trans>Not in {name}&apos;s list</Trans></span>{" "}
                            <Tip label={tr`What is a leftover .torrent file?`}>
                              <Trans>
                                Only its .torrent file is in {name}&apos;s folder: {name} doesn&apos;t list it, so it doesn&apos;t run there. It comes over paused, dated when that file
                                was written, and marked as a leftover.
                              </Trans>
                            </Tip>
                          </div>
                        )}
                        {why && <div className="import-why">{said(why)}</div>}
                        {!why && t.filesProblem && (
                          <div className="import-why"><Trans>{ph({ problem: t.filesProblem })}. If you start it here, any missing data is downloaded again.</Trans></div>
                        )}
                      </td>
                      <td>{t.label ?? ""}</td>
                      {anyTags && <td>{t.tags.map(isolate).join(", ")}</td>}
                      <td>{formatBytes(t.size)}</td>
                      <td>
                        {t.progress === null ? "?" : formatPercent(t.progress)}
                        {t.paused && <> <Trans>(paused)</Trans></>}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            {shown.length === 0 && <p className="muted"><Trans>No torrent matches.</Trans></p>}
          </div>
          {chosen.kind === "new" && !created && (
            <fieldset className="settings-section">
              <legend><Trans>The new space</Trans></legend>
              <div className="field-row">
                <label className="field grow">
                  <span><Trans>Name</Trans></span>
                  <input value={newName} onChange={(e) => setNewName(e.target.value)} />
                </label>
                <label className="field grow">
                  <span><Trans>Short name (in its address)</Trans></span>
                  <input value={newSlug} onChange={(e) => setNewSlug(e.target.value.toLowerCase())} />
                </label>
              </div>
              <label className="field">
                <span><Trans>Storage roots, one per line: the space may save only in these. Empty: anywhere.</Trans></span>
                <ServerFolderList rows={3} value={newRoots} onChange={setNewRoots} pickerTitle={tr`A storage root for the new space`} />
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
            follow={follow}
            setFollow={setFollow}
          />
          {!paused && tickedTorrents.some((t) => !t.paused) && (
            <ClientLoginFields client={client} reach={preview.reach} draft={login} setDraft={setLogin} />
          )}
          {newSpaceProblem && <p className="error-text">{said(newSpaceProblem)}</p>}
          {error && <p className="error-text">{said(error)}</p>}
          <div className="actions">
            <button type="button" className="actions-start" disabled={busy || created !== null} onClick={() => setPreview(null)}>
              <Trans>Back</Trans>
            </button>
            <button type="button" onClick={onClose}>
              <Trans>Cancel</Trans>
            </button>
            <button type="button" className="primary" disabled={busy || (ticked.size === 0 && !follow.on) || newSpaceProblem !== null} onClick={() => void runImport()}>
              {busy ? tr`Starting…` : ticked.size === 0 && follow.on ? tr`Keep importing new torrents` : tr`Import ${{ count: ticked.size }} (${{ size: formatBytes(tickedSize) }})`}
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
  error,
  note,
  onClose,
}: {
  title: string;
  running: boolean;
  failed: string | null;
  progress: ReactNode;
  done: ReactNode;
  /** What else went wrong when it was started. */
  error: string | null;
  note: string | null;
  onClose: () => void;
}) {
  return (
    <>
      <p>{title}</p>
      {running && progress}
      {running && <p className="hint muted"><Trans>This runs on the server: close this and keep working. Its progress stays in the corner of the page.</Trans></p>}
      {failed && <p className="error-text">{said(failed)}</p>}
      {error && <p className="error-text">{said(error)}</p>}
      {note && <p className="hint">{note}</p>}
      {!running && done}
      <div className="actions">
        <button type="button" className="primary" onClick={onClose}>
          {running ? tr`Keep working` : tr`Done`}
        </button>
      </div>
    </>
  );
}

function TakeOverResult({ report }: { report: TakeOverReport }) {
  return (
    <>
      <p className={report.skipped.length > 0 ? "error-text" : "ok-text"}>
        {report.takenOver > 0 &&
          plural(
            { torrents: report.takenOver },
            {
              one: "Took over # torrent: running here now, and stopped in the other client.",
              other: "Took over # torrents: running here now, and stopped in the other client.",
            },
          )}{" "}
        {report.leftStopped > 0 && `${leftStopped(report.leftStopped)} `}
        {report.skipped.length > 0 && tr`${{ count: report.skipped.length }} couldn't be taken over, and stayed paused here:`}
        {report.takenOver === 0 && report.leftStopped === 0 && report.skipped.length === 0 && tr`Nothing was left to take over.`}
      </p>
      <SkippedList skipped={report.skipped} />
    </>
  );
}
