import type { ImportOptions } from "../api/generated/ImportOptions";
import type { ImportPreview } from "../api/generated/ImportPreview";
import type { ImportPreviewTorrent } from "../api/generated/ImportPreviewTorrent";
import { formatBytes } from "../format";
import { carried, labelAfter, renameLabel, settingRows } from "./clientImport";

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
/** The verb for `n` things: `one` for a single one. */
const verb = (n: number, one: string, many: string) => (n === 1 ? one : many);

/** One option: a tick box (or a fixed tick), its name, and what it means for the ticked torrents. */
function Row({
  title,
  fixed = false,
  on,
  set,
  detail,
  children,
}: {
  title: string;
  /** Always comes over. */
  fixed?: boolean;
  on?: boolean;
  set?: (on: boolean) => void;
  detail: React.ReactNode;
  children?: React.ReactNode;
}) {
  return (
    <div className="carry-row">
      <label className="carry-head">
        {set && <input type="checkbox" checked={on} onChange={(e) => set(e.target.checked)} />}
        {fixed && (
          <span className="carry-fixed" aria-label="Always">
            ✓
          </span>
        )}
        <strong>{title}</strong>
      </label>
      <div className="carry-detail muted">{detail}</div>
      {children}
    </div>
  );
}

/**
 * Everything an import brings over from another client, for the ticked torrents: each option with
 * what it amounts to, a box to leave it out, and, for labels, a way to rename them on the
 * way in.
 */
export function ImportWizardOptions({
  client,
  closeFirst,
  preview,
  ticked,
  options: o,
  setOptions,
  defaultSpace,
  paused,
  setPaused,
}: {
  /** The client's name. */
  client: string;
  /** Its torrents start here only once it is closed. */
  closeFirst: boolean;
  preview: ImportPreview;
  ticked: ImportPreviewTorrent[];
  options: ImportOptions;
  setOptions: (o: ImportOptions) => void;
  /** Into the default space, whose settings are the instance's. */
  defaultSpace: boolean;
  paused: boolean;
  setPaused: (on: boolean) => void;
}) {
  const c = carried(ticked, preview.settings.seedLimits);
  const set = <K extends keyof ImportOptions>(k: K) => (v: ImportOptions[K]) => setOptions({ ...o, [k]: v });
  const none = "None of the ticked torrents have any.";
  const settings = settingRows(preview.settings, defaultSpace);
  const anySetting = Object.values(o.settings).some(Boolean);

  return (
    <fieldset className="settings-section carry">
      <legend>What comes over, for the {plural(c.torrents, "ticked torrent")}</legend>

      <Row
        title="Files and progress"
        fixed
        detail={
          <>
            {formatBytes(c.size)} stay where {client} left them, with what it had of them: nothing is downloaded again.
            {c.withRenamedFiles > 0 && ` ${plural(c.renamedFiles, "file")} renamed in ${client} (in ${plural(c.withRenamedFiles, "torrent")}) ${verb(c.renamedFiles, "keeps its name", "keep their names")}.`}
          </>
        }
      />

      <Row
        title="Labels"
        on={o.labels}
        set={set("labels")}
        detail={
          c.labels.length === 0 || (c.labels.length === 1 && c.labels[0]?.[0] === "")
            ? none
            : o.labels
              ? "Change a name to rename it here, or empty it to leave that label behind."
              : "Left behind: the torrents come over without labels."
        }
      >
        {o.labels && c.labels.some(([l]) => l !== "") && (
          <table className="carry-labels">
            <thead>
              <tr>
                <th>In {client}</th>
                <th>Here</th>
              </tr>
            </thead>
            <tbody>
              {c.labels
                .filter(([l]) => l !== "")
                .map(([label, n]) => {
                  const after = labelAfter(o, label);
                  return (
                    <tr key={label}>
                      <td>
                        {label} <span className="muted">({n})</span>
                      </td>
                      <td>
                        <input
                          aria-label={`Label for ${client}'s ${label}`}
                          value={after ?? ""}
                          placeholder="no label"
                          onChange={(e) => setOptions(renameLabel(o, label, e.target.value))}
                        />
                      </td>
                    </tr>
                  );
                })}
            </tbody>
          </table>
        )}
      </Row>

      <Row
        title="Queue order"
        on={o.queueOrder}
        set={set("queueOrder")}
        detail={o.queueOrder ? `Queued in ${client}'s order, after what the space already has.` : `Queued in the order they were added to ${client}.`}
      />

      <Row
        title="Dates added and completed"
        on={o.addedDates}
        set={set("addedDates")}
        detail={
          (o.addedDates ? `Each keeps the dates it was added to ${client} and completed there.` : "Each is added now, with no completed date.") +
          (c.leftovers > 0
            ? ` ${plural(c.leftovers, "leftover .torrent file")} ${client} doesn't list ${verb(c.leftovers, "comes", "come")} over paused${o.addedDates ? ", dated when the file was written" : ""}.`
            : "")
        }
      />

      <Row
        title="Totals and seeding time"
        on={o.totals}
        set={set("totals")}
        detail={
          c.withTotals === 0
            ? none
            : o.totals
              ? `${formatBytes(c.downloaded)} downloaded and ${formatBytes(c.uploaded)} uploaded in all, and the time spent seeding. Ratios and seed limits count from these.`
              : "Start at zero here: ratios and seed limits count from now."
        }
      />

      <Row
        title="Skipped files"
        on={o.skippedFiles}
        set={set("skippedFiles")}
        detail={
          c.withSkippedFiles === 0
            ? none
            : o.skippedFiles
              ? `${plural(c.skippedFiles, "file")} ${client} doesn't download (in ${plural(c.withSkippedFiles, "torrent")}) ${verb(c.skippedFiles, "stays", "stay")} skipped.`
              : `${plural(c.skippedFiles, "file")} ${client} skips ${verb(c.skippedFiles, "is", "are")} downloaded here.`
        }
      />

      <Row
        title={`${client}'s tracker lists`}
        on={o.trackers}
        set={set("trackers")}
        detail={
          c.editedTrackers === 0
            ? `None of the ticked torrents' trackers were changed in ${client}.`
            : o.trackers
              ? `${plural(c.editedTrackers, "torrent")} ${verb(c.editedTrackers, "announces", "announce")} to the trackers as edited in ${client} (a new passkey, say).`
              : `${plural(c.editedTrackers, "torrent")} ${verb(c.editedTrackers, "goes", "go")} back to the trackers in the .torrent file, undoing what was edited in ${client}.`
        }
      />

      <Row
        title="Speed, connection and upload slot limits"
        on={o.torrentLimits}
        set={set("torrentLimits")}
        detail={
          c.withLimits === 0
            ? none
            : o.torrentLimits
              ? `${plural(c.withLimits, "torrent")} ${verb(c.withLimits, "keeps its", "keep their")} own limits.`
              : `${plural(c.withLimits, "torrent")} ${verb(c.withLimits, "loses its", "lose their")} own limits; the space's apply.`
        }
      />

      <Row
        title="Seed limits"
        on={o.seedLimits}
        set={set("seedLimits")}
        detail={
          c.ownSeedLimits === 0
            ? `None of the ticked torrents have seed limits of their own (${client}'s global ones are below).`
            : o.seedLimits
              ? `${plural(c.ownSeedLimits, "torrent")} ${verb(c.ownSeedLimits, "keeps its", "keep their")} own.`
              : `${plural(c.ownSeedLimits, "torrent")} ${verb(c.ownSeedLimits, "loses its", "lose their")} own.`
        }
      />

      <Row
        title="Move when complete"
        on={o.moveCompleted}
        set={set("moveCompleted")}
        detail={
          c.moveCompleted === 0
            ? none
            : o.moveCompleted
              ? `${plural(c.moveCompleted, "torrent")} ${verb(c.moveCompleted, "moves its", "move their")} files where ${client} would once complete, and ${verb(c.moveCompleted, "seeds", "seed")} from there.`
              : `${plural(c.moveCompleted, "torrent")} ${verb(c.moveCompleted, "keeps its", "keep their")} files where they download.`
        }
      />

      <Row
        title="Sequential download"
        on={o.sequential}
        set={set("sequential")}
        detail={
          c.sequential === 0
            ? none
            : o.sequential
              ? `${plural(c.sequential, "torrent")} ${verb(c.sequential, "downloads its", "download their")} files in order, each from start to end.`
              : `${plural(c.sequential, "torrent")} ${verb(c.sequential, "downloads", "download")} rarest pieces first, as usual.`
        }
      />

      <Row
        title="First and last pieces first"
        on={o.firstLast}
        set={set("firstLast")}
        detail={
          c.firstLast === 0
            ? none
            : o.firstLast
              ? `${plural(c.firstLast, "torrent")} ${verb(c.firstLast, "fetches", "fetch")} each file's first and last piece before the rest, for previews.`
              : `${plural(c.firstLast, "torrent")} ${verb(c.firstLast, "downloads", "download")} rarest pieces first, as usual.`
        }
      />

      <Row
        title="Super-seeding"
        on={o.superSeed}
        set={set("superSeed")}
        detail={
          c.superSeed === 0
            ? none
            : o.superSeed
              ? `${plural(c.superSeed, "torrent")} ${verb(c.superSeed, "shows", "show")} peers a piece or two at a time, to get a new torrent's first copy out with less upload.`
              : `${plural(c.superSeed, "torrent")} ${verb(c.superSeed, "seeds", "seed")} as usual, showing peers every piece.`
        }
      />

      <Row
        title="Client private trackers see"
        detail={
          c.privateHosts.length === 0
            ? "None of the ticked torrents are private. Public trackers see apitorrent."
            : `apitorrent. These trackers saw ${client} before, and many allow only approved clients: check that yours allow apitorrent before starting the torrents here.`
        }
      >
        {c.privateHosts.length > 0 && (
          <ul className="carry-hosts">
            {c.privateHosts.map(([host, n]) => (
              <li key={host}>
                {host} <span className="muted">({plural(n, "torrent")})</span>
              </li>
            ))}
          </ul>
        )}
      </Row>

      <Row
        title="Start the running ones here"
        on={!paused}
        set={(on) => setPaused(!on)}
        detail={
          paused
            ? `All come over paused and keep running in ${client}. ${closeFirst ? `Close ${client} before you resume one here.` : "Resuming one here pauses it there first."}`
            : c.running === 0
              ? `None of the ticked torrents run in ${client}: they come over paused.`
              : closeFirst
                ? `${plural(c.running, "torrent")} running in ${client} ${verb(c.running, "starts", "start")} here, once ${client} is closed. The rest come over paused.`
                : `${plural(c.running, "torrent")} running in ${client} ${verb(c.running, "is", "are")} paused there, then started here. The rest come over paused.`
        }
      />

      <div className="carry-row">
        <div className="carry-head">
          <strong>{client}&apos;s own settings</strong>
        </div>
        <div className="carry-detail muted">
          {anySetting
            ? defaultSpace
              ? "The ticked ones replace this instance's settings."
              : `The ticked ones replace the space's settings${o.settings.seedLimits ? "; the seed limits go on each imported torrent, since spaces have none of their own" : ""}.`
            : "None taken: the space keeps its own."}
        </div>
        <ul className="carry-settings">
          {settings.map((r) => (
            <li key={r.key}>
              <label className="check">
                <input type="checkbox" checked={o.settings[r.key]} onChange={(e) => setOptions({ ...o, settings: { ...o.settings, [r.key]: e.target.checked } })} />
                {r.label}: <span className="muted">{r.value}</span>
                {r.changed && <span className="carry-changed">changed in {client}</span>}
              </label>
              {r.note && <div className="carry-detail muted">{r.note}</div>}
            </li>
          ))}
        </ul>
      </div>

      {(c.notCarried.length > 0 || preview.labelOptions.length > 0) && (
        <div className="carry-row">
          <div className="carry-head">
            <span className="carry-fixed carry-no" aria-label="Not carried">
              ✗
            </span>
            <strong>Can&apos;t come over</strong>
          </div>
          <div className="carry-detail muted">apitorrent has nothing like these, so they stay behind:</div>
          <ul className="outcomes muted">
            {c.notCarried.map(([note, n]) => (
              <li key={note}>
                {note} ({plural(n, "torrent")})
              </li>
            ))}
            {preview.labelOptions.map((note) => (
              <li key={note}>{note}</li>
            ))}
          </ul>
        </div>
      )}
    </fieldset>
  );
}
