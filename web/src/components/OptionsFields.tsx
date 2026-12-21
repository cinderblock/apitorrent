import { t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useId } from "react";

import type { TorrentFormat } from "../api/generated/TorrentFormat";
import { formatBytes } from "../format";
import { PIECE_LENGTHS, type OptionsDraft } from "./createTorrentModel";
import { Tip } from "./Tip";

/** What any torrent made here is asked for: format, trackers, and the rest. */
export function OptionsFields({
  draft,
  set,
  flat = false,
}: {
  draft: OptionsDraft;
  set: (change: Partial<OptionsDraft>) => void;
  /** Shows them all, for a place that is folded away itself. */
  flat?: boolean;
}) {
  const id = useId();
  const rest = (
    <>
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
    </>
  );
  return (
    <>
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

      {flat ? (
        rest
      ) : (
        <details className="create-more">
          <summary>
            <Trans>Web seeds, source, and comment</Trans>
          </summary>
          {rest}
        </details>
      )}
    </>
  );
}

function formats(): { value: TorrentFormat; name: string }[] {
  return [
    { value: "hybrid", name: tr`Hybrid` },
    { value: "v1", name: "v1" },
    { value: "v2", name: "v2" },
  ];
}
