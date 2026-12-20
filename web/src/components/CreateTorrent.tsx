import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from "react";

import { ApiRequestError, api, createdTorrentPath } from "../api/client";
import type { CreatedTorrent } from "../api/generated/CreatedTorrent";
import type { TorrentFormat } from "../api/generated/TorrentFormat";
import { desktop, isDesktop } from "../desktop/bridge";
import { formatBytes } from "../format";
import { dismissJob, replaceJob, trackJob, useJob } from "../jobs";
import { useSpaceContext } from "../spaces/context";
import { canSeedFrom, draftProblem, NEW_TORRENT, PIECE_LENGTHS, toRequest, type CreateDraft } from "./createTorrentModel";
import type { JobRef } from "./importDialog";
import { JobProgress } from "./JobProgress";
import { ServerFolderField } from "./ServerFolders";
import { Tip } from "./Tip";
import { copyText } from "./Toast";
import "./createTorrent.css";

function message(e: unknown): string {
  return e instanceof ApiRequestError || e instanceof Error ? e.message : String(e);
}

/**
 * Make a torrent from a file or folder on the server: the form, then the hashing's progress
 * (a background job: closing this leaves it running, in the jobs tray), then the `.torrent`,
 * the magnet link, and seeding the files where they are. With `job`, it opens on that job.
 * A job that fails or is cancelled leads back to the form, as it was filled in.
 */
export function CreateTorrent({ onClose, job: openOn = null }: { onClose: () => void; job?: JobRef | null }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  const ctx = useSpaceContext();
  const [draft, setDraft] = useState<CreateDraft>(NEW_TORRENT);
  const [jobRef, setJobRef] = useState<JobRef | null>(openOn);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const tracked = useJob(jobRef?.slug ?? null, jobRef?.id ?? null);
  const outcome = tracked?.job.outcome ?? null;
  const made = outcome?.kind === "create" ? outcome.torrent : null;
  const failed = outcome?.kind === "failed" ? outcome.message : null;
  const hashing = tracked !== undefined && outcome === null;

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  async function create(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      // Name the space even when it's the page's, so the job stays tied to it if the page moves on.
      const slug = ctx?.current.slug ?? null;
      const job = await api.createTorrent(slug, toRequest(draft, ctx?.current.storageRoots ?? []));
      // The one that failed or was cancelled is over with.
      if (jobRef) dismissJob(jobRef.slug, jobRef.id);
      trackJob(slug, job);
      setJobRef({ slug, id: job.id });
    } catch (err) {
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
      <h2 id={`${id}-title`}>{made ? made.name : tr`Create a torrent`}</h2>
      {hashing ? (
        <>
          <JobProgress job={tracked.job} />
          <p className="hint muted">
            <Trans>This runs on the server: close this and keep working. Its progress stays in the corner of the page.</Trans>
          </p>
          {error && <p className="error-text" role="alert">{error}</p>}
          <div className="actions">
            <button type="button" className="actions-start" disabled={busy} onClick={() => void cancel()}>
              <Trans>Cancel hashing</Trans>
            </button>
            <button type="button" className="primary" onClick={onClose}>
              <Trans>Keep working</Trans>
            </button>
          </div>
        </>
      ) : made && jobRef ? (
        <CreatedView torrent={made} job={jobRef} onAnother={another} onClose={onClose} />
      ) : (
        <CreateForm
          draft={draft}
          setDraft={setDraft}
          storageRoots={ctx?.current.storageRoots ?? []}
          spaceName={ctx && ctx.spaces.length > 1 ? ctx.current.name : null}
          busy={busy}
          error={error ?? failed}
          onSubmit={(e) => void create(e)}
          onClose={onClose}
        />
      )}
    </dialog>
  );
}

function formats(): { value: TorrentFormat; name: string }[] {
  return [
    { value: "hybrid", name: tr`Hybrid` },
    { value: "v1", name: "v1" },
    { value: "v2", name: "v2" },
  ];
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

      <div className="field-row">
        <div className="field">
          <span id={`${id}-format`}>
            <Trans>Format</Trans>{" "}
            <Tip label={tr`About formats`}>
              <Trans>
                Hybrid is v1 and v2 in one, so every client can use it. v2 uses newer, stronger hashes, and needs a client that supports
                it. Some private trackers accept only v1: check their rules.
              </Trans>
            </Tip>
          </span>
          <div className="segmented" role="radiogroup" aria-labelledby={`${id}-format`}>
            {formats().map((f) => (
              <button key={f.value} type="button" role="radio" aria-checked={draft.format === f.value} onClick={() => set({ format: f.value })}>
                {f.name}
              </button>
            ))}
          </div>
        </div>
        <label className="field">
          <span>
            <Trans>Piece size</Trans>
          </span>
          <select value={draft.pieceLength ?? ""} onChange={(e) => set({ pieceLength: e.target.value === "" ? null : Number(e.target.value) })}>
            <option value="">{tr`Automatic`}</option>
            {PIECE_LENGTHS.map((n) => (
              <option key={n} value={n}>
                {formatBytes(n)}
              </option>
            ))}
          </select>
        </label>
      </div>

      <label className="field">
        <span>
          <Trans>Trackers (one URL per line, a blank line between tiers)</Trans>
        </span>
        <textarea rows={4} spellCheck={false} value={draft.trackers} onChange={(e) => set({ trackers: e.target.value })} />
      </label>

      <label className="check">
        <input type="checkbox" checked={draft.private} onChange={(e) => set({ private: e.target.checked })} />
        <span>
          <Trans>Private: peers come only from the trackers</Trans>
        </span>
      </label>

      <details className="create-more">
        <summary>
          <Trans>Web seeds, source, and comment</Trans>
        </summary>
        <label className="field">
          <span>
            <Trans>Web seeds: http or https URLs that serve the same files (one per line)</Trans>
          </span>
          <textarea rows={2} spellCheck={false} value={draft.webSeeds} onChange={(e) => set({ webSeeds: e.target.value })} />
        </label>
        <div className="field-row">
          <label className="field grow">
            <span>
              <Trans>Source (a short name some private trackers ask for)</Trans>
            </span>
            <input value={draft.source} onChange={(e) => set({ source: e.target.value })} />
          </label>
          <label className="field grow">
            <span>
              <Trans>Comment</Trans>
            </span>
            <input value={draft.comment} onChange={(e) => set({ comment: e.target.value })} />
          </label>
        </div>
      </details>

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
          {error ?? problem}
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
  onAnother: () => void;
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
          {error}
        </p>
      )}
      <div className="actions">
        <button type="button" className="actions-start" onClick={onAnother}>
          <Trans>Create another</Trans>
        </button>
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
