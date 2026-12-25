import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from "react";

import { said } from "../i18n/said";
import { ApiRequestError, api, createdTorrentPath } from "../api/client";
import type { CreatedTorrent } from "../api/generated/CreatedTorrent";
import type { Job } from "../api/generated/Job";
import type { PackPreview } from "../api/generated/PackPreview";
import { desktop, isDesktop } from "../desktop/bridge";
import { formatBytes } from "../format";
import { dismissJob, replaceJob, trackJob, useJob } from "../jobs";
import { useSpaceContext } from "../spaces/context";
import { canSeedFrom, draftProblem, NEW_TORRENT, toRequest, type CreateDraft } from "./createTorrentModel";
import type { JobRef } from "./importDialog";
import { JobProgress, jobSummary } from "./JobProgress";
import { OptionsFields } from "./OptionsFields";
import { PackForm } from "./PackForm";
import { newPackDraft, toPackRequest, type PackDraft } from "./packModel";
import { ServerFolderField } from "./ServerFolders";
import { copyText } from "./Toast";
import "./createTorrent.css";

function message(e: unknown): string {
  return e instanceof ApiRequestError || e instanceof Error ? e.message : String(e);
}

/**
 * Make a torrent from a file or folder on the server, or with `pack`, of torrents the space
 * has: the form, then the hashing's progress (a background job: closing this leaves it
 * running, in the jobs tray), then the `.torrent`, the magnet link, and seeding the files
 * where they are. With `job`, it opens on that job. A job that fails or is cancelled leads
 * back to the form, as it was filled in.
 */
export function CreateTorrent({
  onClose,
  job: openOn = null,
  pack = null,
}: {
  onClose: () => void;
  job?: JobRef | null;
  pack?: string[] | null;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  const ctx = useSpaceContext();
  const [draft, setDraft] = useState<CreateDraft>(NEW_TORRENT);
  const [jobRef, setJobRef] = useState<JobRef | null>(openOn);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [needsCopy, setNeedsCopy] = useState(false);
  const [preview, setPreview] = useState<PackPreview | null>(null);
  const [packDraft, setPackDraft] = useState<PackDraft | null>(null);

  const tracked = useJob(jobRef?.slug ?? null, jobRef?.id ?? null);
  const outcome = tracked?.job.outcome ?? null;
  const made = outcome?.kind === "create" ? outcome.torrent : null;
  const failed = outcome?.kind === "failed" ? outcome.message : null;
  const hashing = tracked !== undefined && outcome === null;
  // Followed from the tray after the form was closed: there is no going back to it.
  const packJob = pack === null && tracked?.job.kind === "pack";
  const slug = ctx?.current.slug ?? null;

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  useEffect(() => {
    if (pack === null) return;
    let live = true;
    api.previewPack(slug, pack).then(
      (p) => {
        if (!live) return;
        setPreview(p);
        setPackDraft(newPackDraft(p));
      },
      (e: unknown) => live && setError(message(e)),
    );
    return () => {
      live = false;
    };
  }, [pack, slug]);

  /** Start a job; `slug` names the space even when it's the page's, so the job stays tied to it if the page moves on. */
  async function begin(start: () => Promise<Job>) {
    setBusy(true);
    setError(null);
    setNeedsCopy(false);
    try {
      const job = await start();
      // The one that failed or was cancelled is over with.
      if (jobRef) dismissJob(jobRef.slug, jobRef.id);
      trackJob(slug, job);
      setJobRef({ slug, id: job.id });
    } catch (err) {
      setNeedsCopy(err instanceof ApiRequestError && err.code === "needs_copy");
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  async function cancel() {
    if (!jobRef) return;
    setBusy(true);
    setError(null);
    try {
      await api.cancelJob(jobRef.slug, jobRef.id);
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  function another() {
    setJobRef(null);
    setError(null);
    // The trackers and the rest are likely the same for the next one.
    setDraft((d) => ({ ...d, path: "" }));
  }

  return (
    <dialog ref={dialog} className="dialog wide create-torrent" onClose={onClose} aria-labelledby={`${id}-title`}>
      <h2 id={`${id}-title`}>{made ? made.name : pack !== null || packJob ? tr`Make a pack` : tr`Create a torrent`}</h2>
      {hashing ? (
        <>
          <JobProgress job={tracked.job} />
          <p className="hint muted">
            <Trans>This runs on the server: close this and keep working. Its progress stays in the corner of the page.</Trans>
          </p>
          {error && <p className="error-text" role="alert">{said(error)}</p>}
          <div className="actions">
            <button type="button" className="actions-start" disabled={busy} onClick={() => void cancel()}>
              {tracked.job.kind === "pack" ? tr`Cancel` : tr`Cancel hashing`}
            </button>
            <button type="button" className="primary" onClick={onClose}>
              <Trans>Keep working</Trans>
            </button>
          </div>
        </>
      ) : made && jobRef ? (
        <CreatedView torrent={made} job={jobRef} onAnother={pack === null && !packJob ? another : null} onClose={onClose} />
      ) : pack !== null ? (
        <PackForm
          preview={preview}
          draft={packDraft}
          setDraft={setPackDraft}
          storageRoots={ctx?.current.storageRoots ?? []}
          mayBrowse={ctx?.serverAdmin ?? true}
          busy={busy}
          error={error ?? failed}
          needsCopy={needsCopy}
          onSubmit={(copy) => {
            if (preview && packDraft) void begin(() => api.createPack(slug, toPackRequest(preview, packDraft, copy)));
          }}
          onClose={onClose}
        />
      ) : packJob ? (
        <>
          <p className={failed ? "error-text" : undefined}>{said(jobSummary(tracked.job))}</p>
          <div className="actions">
            <button type="button" className="primary" onClick={onClose}>
              <Trans>Close</Trans>
            </button>
          </div>
        </>
      ) : (
        <CreateForm
          draft={draft}
          setDraft={setDraft}
          storageRoots={ctx?.current.storageRoots ?? []}
          spaceName={ctx && ctx.spaces.length > 1 ? ctx.current.name : null}
          busy={busy}
          error={error ?? failed}
          onSubmit={(e) => {
            e.preventDefault();
            void begin(() => api.createTorrent(slug, toRequest(draft, ctx?.current.storageRoots ?? [])));
          }}
          onClose={onClose}
        />
      )}
    </dialog>
  );
}

export function CreateForm({
  draft,
  setDraft,
  storageRoots,
  spaceName,
  busy,
  error,
  onSubmit,
  onClose,
}: {
  draft: CreateDraft;
  setDraft: (next: CreateDraft) => void;
  storageRoots: readonly string[];
  /** The space it would seed in; `null` when there is only one. */
  spaceName: string | null;
  busy: boolean;
  error: string | null;
  onSubmit: (e: FormEvent) => void;
  onClose: () => void;
}) {
  const id = useId();
  const set = (change: Partial<CreateDraft>) => setDraft({ ...draft, ...change });
  const problem = draftProblem(draft);
  const seedable = canSeedFrom(draft.path, storageRoots);
  return (
    <form onSubmit={onSubmit}>
      <div className="field">
        <label htmlFor={`${id}-path`}>
          <Trans>File or folder on the server</Trans>
        </label>
        <ServerFolderField
          id={`${id}-path`}
          files
          required
          spellCheck={false}
          placeholder={tr`A full path, such as /srv/torrents`}
          value={draft.path}
          onChange={(path) => set({ path })}
          pickerTitle={tr`What to share`}
        />
      </div>

      <OptionsFields draft={draft} set={set} />

      <label className="check">
        <input type="checkbox" checked={draft.seed && seedable} disabled={!seedable} onChange={(e) => set({ seed: e.target.checked })} />
        <span>
          {spaceName === null
            ? tr`Start seeding when it's ready, from where the files are`
            : tr`Start seeding in ${spaceName} when it's ready, from where the files are`}
        </span>
      </label>
      {!seedable && (
        <p className="hint muted">
          <Trans>This is outside the space's storage folders, so it can't be seeded from there. You can still create and download the .torrent file.</Trans>
        </p>
      )}

      {(error ?? problem) && (
        <p className="error-text" role="alert">
          {said(error ?? problem)}
        </p>
      )}
      <div className="actions">
        <button type="button" onClick={onClose}>
          <Trans>Cancel</Trans>
        </button>
        <button type="submit" className="primary" disabled={busy || problem !== null || draft.path.trim() === ""}>
          {busy ? tr`Starting…` : tr`Create torrent`}
        </button>
      </div>
    </form>
  );
}

/** What a finished job made, and what can be done with it. */
export function CreatedView({
  torrent,
  job,
  onAnother,
  onClose,
}: {
  torrent: CreatedTorrent;
  job: JobRef;
  /** `null`: not offered. */
  onAnother: (() => void) | null;
  onClose: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  async function act(what: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await what();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }

  const save = () => act(() => desktop.saveTorrent(createdTorrentPath(job.slug, job.id), `${torrent.name}.torrent`).then(() => undefined));
  const seed = () => act(async () => replaceJob(job.slug, await api.seedCreated(job.slug, job.id)));
  const pieceSize = formatBytes(torrent.pieceLength);
  const facts = [
    formatBytes(torrent.size),
    plural({ files: torrent.files }, { one: "# file", other: "# files" }),
    plural({ pieces: torrent.pieces }, { one: `# piece of ${{ size: pieceSize }}`, other: `# pieces of ${{ size: pieceSize }}` }),
  ];
  return (
    <>
      <p>{facts.join(" · ")}</p>
      <LeftOut torrent={torrent} />
      <div className="create-magnet">
        <input readOnly aria-label={tr`Magnet link`} value={torrent.magnet} onFocus={(e) => e.target.select()} />
        <button type="button" onClick={() => void copyText(torrent.magnet, tr`the magnet link`).then(setCopied)}>
          {copied ? tr`Copied` : tr`Copy magnet link`}
        </button>
      </div>
      {torrent.seeding ? (
        <p className="ok-text">
          <Trans>It's in your torrents now, seeding from {ph({ folder: torrent.savePath })}.</Trans>
        </p>
      ) : (
        torrent.seedProblem && (
          <p className="error-text">
            <Trans>Couldn't start seeding: {ph({ reason: torrent.seedProblem })}</Trans>
          </p>
        )
      )}
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      <div className="actions">
        {onAnother && (
          <button type="button" className="actions-start" onClick={onAnother}>
            <Trans>Create another</Trans>
          </button>
        )}
        {!torrent.seeding && (
          <button type="button" disabled={busy} onClick={() => void seed()}>
            <Trans>Start seeding</Trans>
          </button>
        )}
        {isDesktop() ? (
          <button type="button" className="primary" disabled={busy} onClick={() => void save()}>
            <DownloadLabel />
          </button>
        ) : (
          <a className="create-download" href={createdTorrentPath(job.slug, job.id)} download>
            <DownloadLabel />
          </a>
        )}
        <button type="button" onClick={onClose}>
          <Trans>Done</Trans>
        </button>
      </div>
    </>
  );
}

function DownloadLabel(): ReactNode {
  return <Trans>Download .torrent</Trans>;
}

/** Symlinks in the folder aren't followed, so what they point to isn't in the torrent. */
function LeftOut({ torrent }: { torrent: CreatedTorrent }) {
  const { leftOut, leftOutPaths } = torrent;
  if (leftOut === 0) return null;
  const more = leftOut - leftOutPaths.length;
  return (
    <details className="create-left-out">
      <summary>
        {plural({ leftOut }, { one: "Skipped # symlink or special file", other: "Skipped # symlinks or special files" })}
      </summary>
      <ul className="outcomes muted">
        {leftOutPaths.map((p) => (
          <li key={p}>{p}</li>
        ))}
        {more > 0 && <li>{plural({ more }, { one: "and # more", other: "and # more" })}</li>}
      </ul>
    </details>
  );
}
