import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useId } from "react";

import { said } from "../i18n/said";
import type { PackPreview } from "../api/generated/PackPreview";
import type { PackTorrent } from "../api/generated/PackTorrent";
import { FolderInput } from "../desktop/FolderInput";
import { formatBytes } from "../format";
import { OptionsFields } from "./OptionsFields";
import {
  chooseOrigin,
  episodeLabel,
  missingEpisodes,
  originLabel,
  packProblem,
  pickedTorrents,
  togglePicked,
  type PackDraft,
} from "./packModel";
import { ServerFolderField } from "./ServerFolders";

/** What a pack of torrents the space has will be: filled in by the server, open to changes. */
export function PackForm({
  preview,
  draft,
  setDraft,
  storageRoots,
  mayBrowse,
  busy,
  error,
  needsCopy,
  onSubmit,
  onClose,
}: {
  /** `null` until the server has looked. */
  preview: PackPreview | null;
  draft: PackDraft | null;
  setDraft: (next: PackDraft) => void;
  storageRoots: readonly string[];
  /** May look through the server's folders. */
  mayBrowse: boolean;
  busy: boolean;
  error: string | null;
  /** The server said the files can't be linked there, only copied. */
  needsCopy: boolean;
  onSubmit: (copy: boolean) => void;
  onClose: () => void;
}) {
  const id = useId();
  if (!preview || !draft) {
    return (
      <>
        {error ? (
          <p className="error-text" role="alert">
            {said(error)}
          </p>
        ) : (
          <p className="muted">
            <Trans>Looking at the torrents…</Trans>
          </p>
        )}
        <div className="actions">
          <button type="button" onClick={onClose}>
            <Trans>Cancel</Trans>
          </button>
        </div>
      </>
    );
  }
  const set = (change: Partial<PackDraft>) => setDraft({ ...draft, ...change });
  const picked = pickedTorrents(draft, preview);
  const missing = missingEpisodes(picked);
  const extras = picked.reduce((n, x) => n + x.extras, 0);
  const problem = packProblem(draft, storageRoots);
  const size = formatBytes(picked.reduce((n, x) => n + x.size, 0));
  const Folder = mayBrowse ? ServerFolderField : FolderInput;
  const lone = preview.torrents.length === 1;
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit(false);
      }}
    >
      <fieldset className="pack-torrents">
        <legend>
          {plural({ torrents: picked.length }, { one: `# torrent · ${{ size }}`, other: `# torrents · ${{ size }}` })}
        </legend>
        <ul>
          {preview.torrents.map((x) => (
            <li key={x.id}>
              <PackRow torrent={x} all={picked} checked={draft.picked.has(x.id)} onToggle={() => setDraft(togglePicked(draft, x.id))} />
            </li>
          ))}
        </ul>
      </fieldset>
      {lone && (
        <p className="hint muted">
          <Trans>No other episodes of this release are in this space. To pack other torrents together, select them in the torrent list first.</Trans>
        </p>
      )}
      {missing !== null && (
        <p className="warn-text">
          <Trans>Missing episodes: {ph({ episodes: missing })}</Trans>
        </p>
      )}

      <label className="field">
        <span>
          <Trans>Name of the pack and its folder</Trans>
        </span>
        <input required dir="auto" spellCheck={false} value={draft.name} onChange={(e) => set({ name: e.target.value })} />
      </label>
      <div className="field">
        <label htmlFor={`${id}-folder`}>
          <Trans>Put it in</Trans>
        </label>
        <Folder
          id={`${id}-folder`}
          required
          spellCheck={false}
          value={draft.savePath}
          onChange={(savePath) => set({ savePath })}
          pickerTitle={tr`Where the pack goes`}
        />
      </div>

      {preview.origins.length > 1 && (
        <fieldset className="pack-origins">
          <legend>
            <Trans>Choose the pack's tracker. The torrents have different trackers or settings.</Trans>
          </legend>
          {preview.origins.map((o, i) => (
            <label key={i} className="check">
              <input type="radio" name={`${id}-origin`} checked={draft.origin === i} onChange={() => setDraft(chooseOrigin(draft, preview, i))} />
              <span>
                {originLabel(o)}{" "}
                <span className="muted">{plural({ torrents: o.torrents }, { one: "(# torrent)", other: "(# torrents)" })}</span>
              </span>
            </label>
          ))}
        </fieldset>
      )}

      {extras > 0 && (
        <label className="check">
          <input type="checkbox" checked={draft.extras} onChange={(e) => set({ extras: e.target.checked })} />
          <span>
            {plural(
              { extras },
              {
                one: "Keep each torrent in its own folder, and include # extra file (such as a sample, .nfo file, or picture)",
                other: "Keep each torrent in its own folder, and include # extra files (such as samples, .nfo files, and pictures)",
              },
            )}
          </span>
        </label>
      )}
      <label className="check">
        <input type="checkbox" checked={draft.seed} onChange={(e) => set({ seed: e.target.checked })} />
        <span>
          <Trans>Start seeding when it's ready</Trans>
        </span>
      </label>

      <details className="create-more">
        <summary>
          <Trans>Format, trackers, source, and comment</Trans>
        </summary>
        <OptionsFields flat draft={draft.options} set={(change) => set({ options: { ...draft.options, ...change } })} />
      </details>

      {!needsCopy && (
        <p className="hint muted">
          <Trans>The files are linked, not copied, so the pack takes no extra disk space. The original torrents keep seeding.</Trans>
        </p>
      )}
      {error ? (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      ) : (
        problem && <p className="hint">{problem}</p>
      )}
      <div className="actions">
        <button type="button" onClick={onClose}>
          <Trans>Cancel</Trans>
        </button>
        {needsCopy && (
          <button type="button" disabled={busy || problem !== null} onClick={() => onSubmit(true)}>
            <Trans>Copy the files instead</Trans>
          </button>
        )}
        <button type="submit" className="primary" disabled={busy || problem !== null}>
          {busy ? tr`Starting…` : tr`Make pack`}
        </button>
      </div>
    </form>
  );
}

function PackRow({
  torrent,
  all,
  checked,
  onToggle,
}: {
  torrent: PackTorrent;
  all: readonly PackTorrent[];
  checked: boolean;
  onToggle: () => void;
}) {
  const label = episodeLabel(torrent);
  const doubled = !checked && torrent.complete && label !== "" && all.some((x) => episodeLabel(x) === label);
  const note = !torrent.complete ? tr`not finished` : doubled ? tr`another release is picked` : formatBytes(torrent.size);
  return (
    <label className="check">
      <input type="checkbox" checked={checked} disabled={!torrent.complete} onChange={onToggle} />
      {label !== "" && <span className="pack-episode">{label}</span>}
      <span className="pack-name" dir="auto">{torrent.name}</span>
      <span className="muted">{note}</span>
    </label>
  );
}
