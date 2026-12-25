import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import { isolate } from "../i18n/direction";
import type { ImportOptions } from "../api/generated/ImportOptions";
import type { ImportPreview } from "../api/generated/ImportPreview";
import type { ImportPreviewTorrent } from "../api/generated/ImportPreviewTorrent";
import { formatBytes } from "../format";
import { carried, labelAfter, renameLabel, settingRows } from "./clientImport";
import { ArrivalChoice, arrivalWords } from "./FollowedClients";

/** Whether to go on importing what the client gets later, and what becomes of it. */
export interface Follow {
  on: boolean;
  takeOver: boolean;
}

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
          <span className="carry-fixed" aria-label={t`Always`}>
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
  follow,
  setFollow,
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
  follow: Follow;
  setFollow: (f: Follow) => void;
}) {
  const c = carried(ticked, preview.settings.seedLimits);
  const set = <K extends keyof ImportOptions>(k: K) => (v: ImportOptions[K]) => setOptions({ ...o, [k]: v });
  const none = t`None of the ticked torrents have any.`;
  const settings = settingRows(preview.settings, defaultSpace);
  const anySetting = Object.values(o.settings).some(Boolean);

  return (
    <fieldset className="settings-section carry">
      <legend>
        {plural({ count: c.torrents }, { one: "What comes over, for the # ticked torrent", other: "What comes over, for the # ticked torrents" })}
      </legend>

      <Row
        title={t`Files and progress`}
        fixed
        detail={
          <>
            <Trans>{ph({ size: formatBytes(c.size) })} stay where {client} left them, with what it had of them: nothing is downloaded again.</Trans>
            {c.withRenamedFiles > 0 && (
              <>
                {" "}
                {plural({ files: c.renamedFiles }, {
                  one: `# file renamed in ${client} keeps its name.`,
                  other: `# files renamed in ${client} keep their names (in ${plural({ torrents: c.withRenamedFiles }, { one: "# torrent", other: "# torrents" })}).`,
                })}
              </>
            )}
          </>
        }
      />

      <Row
        title={t`Labels`}
        on={o.labels}
        set={set("labels")}
        detail={
          c.labels.length === 0 || (c.labels.length === 1 && c.labels[0]?.[0] === "")
            ? none
            : o.labels
              ? t`Change a name to rename it here, or empty it to leave that label behind.`
              : t`Left behind: the torrents come over without labels.`
        }
      >
        {o.labels && c.labels.some(([l]) => l !== "") && (
          <table className="carry-labels">
            <thead>
              <tr>
                <th><Trans>In {client}</Trans></th>
                <th><Trans>Here</Trans></th>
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
                          aria-label={t`Label for ${client}'s ${label}`}
                          value={after ?? ""}
                          placeholder={t`no label`}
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
        title={t`Tags`}
        on={o.tags}
        set={set("tags")}
        detail={
          c.tags.length === 0
            ? none
            : o.tags
              ? c.tags.map(([tag, n]) => `${isolate(tag)} (${n})`).join(", ")
              : t`Left behind: the torrents come over without tags.`
        }
      />

      <Row
        title={t`Queue order`}
        on={o.queueOrder}
        set={set("queueOrder")}
        detail={o.queueOrder ? t`Queued in ${client}'s order, after what the space already has.` : t`Queued in the order they were added to ${client}.`}
      />

      <Row
        title={t`Dates added and completed`}
        on={o.addedDates}
        set={set("addedDates")}
        detail={
          (o.addedDates ? t`Each keeps the dates it was added to ${client} and completed there.` : t`Each is added now, with no completed date.`) +
          (c.leftovers > 0
            ? ` ${
                o.addedDates
                  ? plural({ files: c.leftovers }, { one: `# leftover .torrent file ${client} doesn't list comes over paused, dated when the file was written.`, other: `# leftover .torrent files ${client} doesn't list come over paused, dated when the file was written.` })
                  : plural({ files: c.leftovers }, { one: `# leftover .torrent file ${client} doesn't list comes over paused.`, other: `# leftover .torrent files ${client} doesn't list come over paused.` })
              }`
            : "")
        }
      />

      <Row
        title={t`Totals and seeding time`}
        on={o.totals}
        set={set("totals")}
        detail={
          c.withTotals === 0
            ? none
            : o.totals
              ? t`${{ downloaded: formatBytes(c.downloaded) }} downloaded and ${{ uploaded: formatBytes(c.uploaded) }} uploaded in all, and the time spent seeding. Ratios and seed limits count from these. They aren't announced to trackers again.`
              : t`Start at zero here: ratios and seed limits count from now.`
        }
      />

      <Row
        title={t`Skipped files`}
        on={o.skippedFiles}
        set={set("skippedFiles")}
        detail={
          c.withSkippedFiles === 0
            ? none
            : o.skippedFiles
              ? plural({ files: c.skippedFiles }, {
                  one: `# file skipped in ${client} stays skipped here.`,
                  other: `# files skipped in ${client} stay skipped here (in ${plural({ torrents: c.withSkippedFiles }, { one: "# torrent", other: "# torrents" })}).`,
                })
              : plural({ files: c.skippedFiles }, { one: `# file ${client} skips is downloaded here.`, other: `# files ${client} skips are downloaded here.` })
        }
      />

      <Row
        title={t`${client}'s tracker lists`}
        on={o.trackers}
        set={set("trackers")}
        detail={
          c.editedTrackers === 0
            ? t`None of the ticked torrents' trackers were changed in ${client}.`
            : o.trackers
              ? plural({ torrents: c.editedTrackers }, { one: `# torrent announces to the trackers as edited in ${client} (a new passkey, say).`, other: `# torrents announce to the trackers as edited in ${client} (a new passkey, say).` })
              : plural({ torrents: c.editedTrackers }, { one: `# torrent goes back to the trackers in the .torrent file, undoing what was edited in ${client}.`, other: `# torrents go back to the trackers in the .torrent file, undoing what was edited in ${client}.` })
        }
      />

      <Row
        title={t`Speed, connection, and upload slot limits`}
        on={o.torrentLimits}
        set={set("torrentLimits")}
        detail={
          c.withLimits === 0
            ? none
            : o.torrentLimits
              ? plural({ torrents: c.withLimits }, { one: `# torrent keeps its own limits.`, other: `# torrents keep their own limits.` })
              : plural({ torrents: c.withLimits }, { one: `# torrent loses its own limits; the space's apply.`, other: `# torrents lose their own limits; the space's apply.` })
        }
      />

      <Row
        title={t`Seed limits`}
        on={o.seedLimits}
        set={set("seedLimits")}
        detail={
          c.ownSeedLimits === 0
            ? t`None of the ticked torrents have seed limits of their own (${client}'s global ones are below).`
            : o.seedLimits
              ? plural({ torrents: c.ownSeedLimits }, { one: `# torrent keeps its own.`, other: `# torrents keep their own.` })
              : plural({ torrents: c.ownSeedLimits }, { one: `# torrent loses its own.`, other: `# torrents lose their own.` })
        }
      />

      <Row
        title={t`Move when complete`}
        on={o.moveCompleted}
        set={set("moveCompleted")}
        detail={
          c.moveCompleted === 0
            ? none
            : o.moveCompleted
              ? plural({ torrents: c.moveCompleted }, { one: `# torrent moves its files to where ${client} would move them when complete, and seeds from there.`, other: `# torrents move their files to where ${client} would move them when complete, and seed from there.` })
              : plural({ torrents: c.moveCompleted }, { one: `# torrent keeps its files where they download.`, other: `# torrents keep their files where they download.` })
        }
      />

      <Row
        title={t`Sequential download`}
        on={o.sequential}
        set={set("sequential")}
        detail={
          c.sequential === 0
            ? none
            : o.sequential
              ? plural({ torrents: c.sequential }, { one: `# torrent downloads its files in order, each from start to end.`, other: `# torrents download their files in order, each from start to end.` })
              : plural({ torrents: c.sequential }, { one: `# torrent downloads rarest pieces first, as usual.`, other: `# torrents download rarest pieces first, as usual.` })
        }
      />

      <Row
        title={t`First and last pieces first`}
        on={o.firstLast}
        set={set("firstLast")}
        detail={
          c.firstLast === 0
            ? none
            : o.firstLast
              ? plural({ torrents: c.firstLast }, { one: `# torrent fetches each file's first and last piece before the rest, for previews.`, other: `# torrents fetch each file's first and last piece before the rest, for previews.` })
              : plural({ torrents: c.firstLast }, { one: `# torrent downloads rarest pieces first, as usual.`, other: `# torrents download rarest pieces first, as usual.` })
        }
      />

      <Row
        title={t`Super-seeding`}
        on={o.superSeed}
        set={set("superSeed")}
        detail={
          c.superSeed === 0
            ? none
            : o.superSeed
              ? plural({ torrents: c.superSeed }, { one: `# torrent shows peers a piece or two at a time, to get a new torrent's first copy out with less upload.`, other: `# torrents show peers a piece or two at a time, to get a new torrent's first copy out with less upload.` })
              : plural({ torrents: c.superSeed }, { one: `# torrent seeds as usual, showing peers every piece.`, other: `# torrents seed as usual, showing peers every piece.` })
        }
      />

      <Row
        title={t`Client private trackers see`}
        detail={
          c.privateHosts.length === 0
            ? t`None of the ticked torrents are private. Public trackers see apitorrent.`
            : t`apitorrent. These trackers saw ${client} before, and many allow only approved clients: check that yours allow apitorrent before starting the torrents here.`
        }
      >
        {c.privateHosts.length > 0 && (
          <ul className="carry-hosts">
            {c.privateHosts.map(([host, n]) => (
              <li key={host}>
                {host} <span className="muted">({plural(n, { one: "# torrent", other: "# torrents" })})</span>
              </li>
            ))}
          </ul>
        )}
      </Row>

      <Row
        title={t`Start the running ones here`}
        on={!paused}
        set={(on) => setPaused(!on)}
        detail={
          paused
            ? closeFirst
              ? t`All come over paused, and nothing changes in ${client}. Close ${client} before you resume one here.`
              : t`All come over paused, and nothing changes in ${client}. Resuming one here pauses it there first.`
            : c.running === 0
              ? t`None of the ticked torrents run in ${client}: they come over paused.`
              : closeFirst
                ? plural({ torrents: c.running }, { one: `Close ${client} first, so that the # torrent running there can start here. The rest come over paused.`, other: `Close ${client} first, so that the # torrents running there can start here. The rest come over paused.` })
                : plural({ torrents: c.running }, { one: `# torrent running in ${client} is paused there, then started here. The rest come over paused.`, other: `# torrents running in ${client} are paused there, then started here. The rest come over paused.` })
        }
      />

      <Row
        title={t`Keep importing new torrents`}
        on={follow.on}
        set={(on) => setFollow({ ...follow, on })}
        detail={
          follow.on
            ? t`apitorrent checks ${client} every minute and imports new torrents added there, using the choices above. Torrents you leave unticked or later remove here won't be imported. New torrents can take a few minutes to appear. You can stop importing anytime under Settings → Import.`
            : t`Torrents added to ${client} later won't be imported.`
        }
      >
        {follow.on && (
          <div className="field">
            <ArrivalChoice takeOver={follow.takeOver} setTakeOver={(takeOver) => setFollow({ ...follow, takeOver })} client={client} />
            <span className="muted">{arrivalWords(client, follow.takeOver, closeFirst)}</span>
          </div>
        )}
      </Row>

      <div className="carry-row">
        <div className="carry-head">
          <strong><Trans>{client}&apos;s own settings</Trans></strong>
        </div>
        <div className="carry-detail muted">
          {anySetting
            ? defaultSpace
              ? t`The ticked ones replace this instance's settings.`
              : o.settings.seedLimits
                ? t`The ticked ones replace the space's settings; the seed limits go on each imported torrent, since spaces have none of their own.`
                : t`The ticked ones replace the space's settings.`
            : t`None taken: the space keeps its own.`}
        </div>
        <ul className="carry-settings">
          {settings.map((r) => (
            <li key={r.key}>
              <label className="check">
                <input type="checkbox" checked={o.settings[r.key]} onChange={(e) => setOptions({ ...o, settings: { ...o.settings, [r.key]: e.target.checked } })} />
                {r.label}: <span className="muted">{r.value}</span>
                {r.changed && <span className="carry-changed"><Trans>changed in {client}</Trans></span>}
              </label>
              {r.note && <div className="carry-detail muted">{r.note}</div>}
            </li>
          ))}
        </ul>
      </div>

      {(c.notCarried.length > 0 || preview.labelOptions.length > 0) && (
        <div className="carry-row">
          <div className="carry-head">
            <span className="carry-fixed carry-no" aria-label={t`Not carried`}>
              ✗
            </span>
            <strong><Trans>Can&apos;t come over</Trans></strong>
          </div>
          <div className="carry-detail muted"><Trans>apitorrent has nothing like these, so they stay behind:</Trans></div>
          <ul className="outcomes muted">
            {c.notCarried.map(([note, n]) => (
              <li key={note}>
                {note} ({plural(n, { one: "# torrent", other: "# torrents" })})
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
