// The other clients found on the server, each with a button that brings everything over: what
// it has goes into a space here, what runs there runs here, and what is stopped stays stopped.
// It says what will happen before the click, and stops to ask only when it has to. What is
// decided is in `oneClick.ts`; the import itself runs on the server as a background job.

import { ph, plural, t } from "@lingui/core/macro";
import { Plural, Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import { said } from "../i18n/said";
import { isolate } from "../i18n/direction";
import { ApiRequestError, api } from "../api/client";
import type { ClientInstall } from "../api/generated/ClientInstall";
import type { ImportPreview } from "../api/generated/ImportPreview";
import { listAnd } from "../i18n/list";
import { running, trackJob, useJobs } from "../jobs";
import { navigateIn, usePath } from "../router";
import { spacesApi } from "../spaces/api";
import { loadSpaceContext, useSpaceContext } from "../spaces/context";
import { ClientLoginFields, NO_LOGIN, loginOf, type LoginDraft } from "./ClientLoginFields";
import { DEFAULT_OPTIONS, newSpaceFor, rootsOf } from "./clientImport";
import { clientName } from "./clients";
import { showImport, type NewSpaceSeed } from "./importDialog";
import { byReason, outlook, placeFor, type Place } from "./oneClick";

function message(e: unknown): string {
  return e instanceof ApiRequestError ? e.message : String(e);
}

/** How many reasons, and torrents for each, a card lists before it counts the rest. */
const REASONS = 4;
const NAMES = 5;

/**
 * A card for each client found on the server that has torrents to bring over. `seed`: the new
 * space they go into, as the space editor has it; `onStart` runs once an import into it has
 * started. `children` are shown when there is no card.
 */
export function FoundClients({ seed, onStart, children }: { seed?: () => NewSpaceSeed | null; onStart?: () => void; children?: ReactNode }) {
  const [found, setFound] = useState<ClientInstall[]>([]);
  const [error, setError] = useState<string | null>(null);
  // What is imported changes when a job ends.
  const ended = useJobs().filter((j) => !running(j)).length;
  useEffect(() => {
    let gone = false;
    api.findClients().then(
      (f) => !gone && setFound(f),
      (e: unknown) => !gone && setError(message(e)),
    );
    return () => {
      gone = true;
    };
  }, [ended]);
  // One with no torrents has nothing to bring over; one that couldn't be read says why.
  const shown = [...found.filter((f) => f.problem === null && (f.torrents ?? 0) > 0), ...found.filter((f) => f.problem !== null)];
  return (
    <>
      {error && <p className="error-text"><Trans>Couldn&apos;t look for other clients on this server: {error}</Trans></p>}
      {shown.length === 0 ? children : (
        <div className="found-cards">
          {shown.map((f) => (
            <FoundCard key={`${f.client}:${f.configDir}`} found={found} install={f} {...(seed ? { seed } : {})} {...(onStart ? { onStart } : {})} />
          ))}
        </div>
      )}
    </>
  );
}

function FoundCard({ install: f, found, seed, onStart }: { install: ClientInstall; found: ClientInstall[]; seed?: () => NewSpaceSeed | null; onStart?: () => void }) {
  const ctx = useSpaceContext();
  const client = clientName(f.client);
  const [plan, setPlan] = useState<{ place: Place; preview: ImportPreview } | null>(null);
  // Imported already, but the client may still run them.
  const [waiting, setWaiting] = useState(0);
  const [login, setLogin] = useState<LoginDraft>(NO_LOGIN);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [looks, setLooks] = useState(0);
  // The space editor's form changes as it is typed: read when it's needed, without looking again.
  const form = useRef(seed);
  form.current = seed;
  const look = useCallback(
    () =>
      placeFor(f, { found, ctx, seed: form.current?.() ?? null }, (slug, newSpace) =>
        api.previewImport(f.client, { configDir: f.configDir, pathMap: [], newSpace, connection: null }, slug),
      ),
    [f, found, ctx],
  );
  const jobs = useJobs();
  const path = usePath();

  useEffect(() => {
    if (f.problem !== null) return;
    let gone = false;
    setError(null);
    look()
      .then(async (p) => {
        const present = p.place.kind === "existing" && p.preview.torrents.some((x) => x.present);
        const still = present ? await api.importsWaiting(p.place.slug) : [];
        if (gone) return;
        setWaiting(still.filter((w) => w.client === f.client).reduce((n, w) => n + w.torrents, 0));
        setPlan(p);
      })
      .catch((e: unknown) => !gone && setError(message(e)));
    return () => {
      gone = true;
    };
  }, [f, look, looks]);

  const head = (
    <div className="found-card-head">
      <strong>{f.name === client ? client : `${client} · ${f.name}`}</strong>
      <code>{f.configDir}</code>
    </div>
  );
  if (f.problem !== null) {
    return (
      <section className="found-card">
        {head}
        <p className="error-text">{said(f.problem)}</p>
      </section>
    );
  }
  if (!plan) {
    return (
      <section className="found-card">
        {head}
        {error ? <p className="error-text">{said(error)}</p> : <p className="muted"><Trans>Looking at its torrents…</Trans></p>}
        {error && (
          <div className="actions">
            <button type="button" onClick={() => setLooks((n) => n + 1)}><Trans>Try again</Trans></button>
            <button type="button" onClick={() => showImport()}><Trans>Options…</Trans></button>
          </div>
        )}
      </section>
    );
  }

  const { place, preview } = plan;
  const roots = seed?.()?.settings.storageRoots ?? [];
  const o = outlook(f, preview, roots);
  const count = o.come.length;
  const space = seed?.()?.name.trim() || place.name;
  const importing = jobs.some((j) => running(j) && j.job.kind === "import" && j.slug === (place.slug ?? null));
  const options = () => showImport(null, seed?.() ?? null, { client: f.client, configDir: f.configDir, place });

  async function bring() {
    setBusy(true);
    setError(null);
    try {
      let { slug } = place;
      if (place.kind === "new") {
        // As the form is now, not as it was when the card looked.
        const now = seed?.() ?? null;
        const made = await spacesApi.create(
          newSpaceFor(
            {
              client,
              configDir: f.configDir,
              slug: now?.slug || place.slug,
              name: now?.name.trim() || place.name,
              roots: now && now.settings.storageRoots.length > 0 ? now.settings.storageRoots : rootsOf(preview),
              downloadLocation: preview.downloadLocation,
            },
            now,
          ),
        );
        slug = made.slug;
        // If the import can't start, the next try uses this space instead of another.
        setPlan({ place: { kind: "existing", slug, name: made.name }, preview });
      }
      const filter = { labels: [], excludeLabels: [], trackers: [], savePaths: [], complete: null, paused: null, name: null, ids: o.come.map((x) => x.id) };
      const request = { configDir: f.configDir, pathMap: [], paused: true, filter, options: DEFAULT_OPTIONS, login: loginOf(login), takeOver: true };
      const job = await api.startImport(f.client, request, slug);
      trackJob(slug, job);
      showImport({ slug, id: job.id });
      onStart?.();
      if (place.kind === "new") void loadSpaceContext();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }

  if (o.elsewhere) {
    return (
      <section className="found-card">
        {head}
        <p><Plural value={{ count: f.importedElsewhere }} one="# of its torrents is already in another space." other="# of its torrents are already in another space." /></p>
        <div className="actions">
          <button type="button" onClick={options}><Trans>Options…</Trans></button>
        </div>
      </section>
    );
  }
  // That page lists what is waiting in its space, right below.
  const listed = path === "/settings/import" && (place.slug === null || place.slug === ctx?.current.slug);
  const home = place.kind === "existing" && place.slug !== null && place.slug !== ctx?.current.slug ? place.slug : null;
  return (
    <section className="found-card">
      {head}
      {count > 0 ? (
        <>
          <p>
            {place.kind === "new"
              ? plural({ torrents: count }, { one: `Brings # torrent into a new space, ${space}.`, other: `Brings # torrents into a new space, ${space}.` })
              : space === ""
                ? plural({ torrents: count }, { one: "Brings # torrent here.", other: "Brings # torrents here." })
                : plural({ torrents: count }, { one: `Brings # torrent into the space ${space}.`, other: `Brings # torrents into the space ${space}.` })}{" "}
            <Trans>The files stay where they are, and nothing is copied or downloaded again.</Trans>
          </p>
          <ul className="outcomes">
            {o.running > 0 && (
              <li>
                {preview.reach.state === "notRunning"
                  ? plural({ torrents: o.running }, { one: "# was running, so it starts here.", other: "# were running, so they start here." })
                  : plural(
                      { torrents: o.running },
                      { one: `# is running: it stops in ${client}, then starts here.`, other: `# are running: they stop in ${client}, then start here.` },
                    )}
              </li>
            )}
            {o.stopped > 0 && <li>{plural({ torrents: o.stopped }, { one: "# is stopped there, and stays paused here.", other: "# are stopped there, and stay paused here." })}</li>}
            {o.here > 0 && <li className="muted">{plural({ torrents: o.here }, { one: "# is already here.", other: "# are already here." })}</li>}
          </ul>
        </>
      ) : (
        o.here > 0 && (
          <p className="muted">
            {plural({ torrents: o.here }, { one: `# of its torrents is in the space ${space}.`, other: `# of its torrents are in the space ${space}.` })}
          </p>
        )
      )}
      {waiting > 0 && (
        <p>{plural({ torrents: waiting }, { one: `# is paused here until it has stopped in ${client}.`, other: `# are paused here until they have stopped in ${client}.` })}</p>
      )}
      {o.private > 0 && (
        <div className="found-card-note">
          <p>
            {plural(
              { torrents: o.private },
              {
                one: "# is private. Many private trackers allow only the clients they approve. Check that these allow apitorrent first:",
                other: "# are private. Many private trackers allow only the clients they approve. Check that these allow apitorrent first:",
              },
            )}
          </p>
          <p><strong>{listAnd(o.privateHosts)}</strong></p>
        </div>
      )}
      {o.left.length > 0 && <Left left={byReason(o.left)} count={o.left.length} filesMissing={o.filesMissing} />}
      {o.needs === "close" && (
        <p className="found-card-note">
          <Trans>Close {client} first, then check again. You can bring its torrents over once it is closed.</Trans>
        </p>
      )}
      {(o.needs === "login" || o.needs === "reach") && <ClientLoginFields client={f.client} reach={preview.reach} draft={login} setDraft={setLogin} />}
      {error && <p className="error-text">{said(error)}</p>}
      <div className="actions">
        {waiting > 0 && place.kind === "existing" && !listed && (
          <button type="button" onClick={() => navigateIn(place.slug, "/settings/import")}>
            <Trans>Take them over…</Trans>
          </button>
        )}
        {count === 0 && home !== null && (
          <button type="button" onClick={() => navigateIn(home, "/")}><Trans>Open the space</Trans></button>
        )}
        {(count > 0 || o.left.length > 0) && <button type="button" onClick={options}><Trans>Options…</Trans></button>}
        {o.needs !== "nothing" && <button type="button" disabled={busy} onClick={() => setLooks((n) => n + 1)}><Trans>Check again</Trans></button>}
        {count > 0 && o.needs !== "close" && (
          <button type="button" className="primary" disabled={busy || importing || (o.needs !== "nothing" && loginOf(login) === null)} onClick={() => void bring()}>
            {busy ? t`Starting…` : plural({ torrents: count }, { one: "Bring # torrent over", other: "Bring # torrents over" })}
          </button>
        )}
      </div>
    </section>
  );
}

/** The torrents a click leaves behind, and why. */
function Left({ left, count, filesMissing }: { left: { reason: string; names: string[] }[]; count: number; filesMissing: boolean }) {
  const more = left.slice(REASONS).reduce((n, g) => n + g.names.length, 0);
  return (
    <div className="found-card-note">
      <p>{plural({ torrents: count }, { one: "# can't come over yet:", other: "# can't come over yet:" })}</p>
      <ul className="outcomes">
        {left.slice(0, REASONS).map(({ reason, names }) => (
          <li key={reason}>
            {names.slice(0, NAMES).map(isolate).join(", ")}
            {names.length > NAMES && <> <Trans>and {ph({ count: names.length - NAMES })} more</Trans></>}: <span className="muted">{said(reason)}</span>
          </li>
        ))}
        {more > 0 && <li><Trans>And {more} more: Options lists them all.</Trans></li>}
      </ul>
      {filesMissing && <p className="muted"><Trans>If the files are in another folder, set the path in Options.</Trans></p>}
    </div>
  );
}
