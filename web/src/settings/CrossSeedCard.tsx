// Settings → Library → Cross-seeding: whether finished torrents are searched for without being
// asked, how patiently, and where matches go (saved with the page's Save bar). Under it, how the
// search goes in this space, and the matches that wait for a decision.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState } from "react";

import { said } from "../i18n/said";
import { crossSeedApi } from "../api/client";
import type { CrossSeedOverview } from "../api/generated/CrossSeedOverview";
import { describeError } from "../auth/flow";
import { CrossSeedMatches } from "../components/CrossSeedMatches";
import { MAX_PAUSE_SECS } from "../components/crossSeedModel";
import { ServerFolderField } from "../components/ServerFolders";
import { AmountInput, ChoiceCards, SettingCard, SettingRow, ToggleRow, type Choice } from "./controls";
import type { DraftProps } from "./ServerSections";

const POLL_MS = 5000;
const MAX_PER_DAY = 10_000;
const MAX_REPEAT_DAYS = 3650;

const INCOMPLETE: readonly Choice<DraftProps["draft"]["crossSeed"]["incomplete"]>[] = [
  { value: "offer", label: t`List it`, description: t`Nothing is downloaded until you add it.` },
  { value: "add", label: t`Add it`, description: t`Your files are linked and the rest is downloaded, which trackers count as a download.` },
];

export function CrossSeedCard({ draft, update, saved, serverAdmin }: DraftProps) {
  const [now, setNow] = useState<CrossSeedOverview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => {
    crossSeedApi.overview().then(
      (o) => {
        setNow(o);
        setError(null);
      },
      (e: unknown) => setError(describeError(e)),
    );
  }, []);
  useEffect(() => {
    if (!serverAdmin) return;
    load();
    const timer = setInterval(load, POLL_MS);
    return () => clearInterval(timer);
  }, [load, serverAdmin, saved.crossSeed.automatic]);

  async function act(f: () => Promise<unknown>) {
    setBusy(true);
    let failed: string | null = null;
    try {
      await f();
    } catch (e) {
      failed = describeError(e);
    }
    try {
      setNow(await crossSeedApi.overview());
    } catch (e) {
      failed ??= describeError(e);
    }
    setError(failed);
    setBusy(false);
  }

  const c = draft.crossSeed;
  const set = (patch: Partial<typeof c>) => update({ crossSeed: { ...c, ...patch } });
  return (
    <SettingCard
      title={t`Cross-seeding`}
      description={t`Find torrents on your indexers with the same files as a finished torrent, and seed them too. A complete match is linked to the files you have, checked, and seeded without downloading anything. Your files are never changed. For one torrent, choose “Cross-seed…” in its menu.`}
    >
      <ToggleRow
        label={t`Search for finished torrents automatically`}
        description={t`One at a time, the most recently finished first, in every space, on that space's own indexers. Check your indexers' rules first.`}
        checked={c.automatic}
        // The number of searches is hidden while this is off: it mustn't stay blank then.
        onChange={(automatic) => set({ automatic, perDay: c.perDay || saved.crossSeed.perDay })}
      >
        <SettingRow label={t`Searches per indexer in 24 hours`} description={t`Many indexers limit how often you may search. The searches you start count too, but this limit doesn't stop them.`} htmlFor="s-cross-per-day">
          <AmountInput id="s-cross-per-day" value={c.perDay} max={MAX_PER_DAY} onChange={(perDay) => set({ perDay })} />
        </SettingRow>
        <SettingRow label={t`Search for a torrent again after`} description={t`Leave blank to search for each torrent only once.`} htmlFor="s-cross-repeat">
          <AmountInput id="s-cross-repeat" value={c.repeatDays} unit={t`days`} placeholder={t`Never`} max={MAX_REPEAT_DAYS} onChange={(repeatDays) => set({ repeatDays })} />
        </SettingRow>
      </ToggleRow>
      <SettingRow label={t`Pause between searches`} description={t`At least 30 seconds. Also applies to the searches you start.`} htmlFor="s-cross-pause">
        <AmountInput id="s-cross-pause" value={c.pauseSecs} unit={t`seconds`} max={MAX_PAUSE_SECS} onChange={(pauseSecs) => set({ pauseSecs })} />
      </SettingRow>
      <SettingRow label={t`When some of a match's files are missing`} wide>
        <ChoiceCards label={t`When some of a match's files are missing`} columns={2} value={c.incomplete} options={INCOMPLETE} onChange={(incomplete) => set({ incomplete })} />
      </SettingRow>
      <SettingRow
        label={t`Folder for matches`}
        description={t`A folder on the server, on the same drive as your downloads, so that files can be linked. Leave blank to use a “cross-seeds” folder in each torrent's save folder.`}
        htmlFor="s-cross-folder"
        wide
      >
        <ServerFolderField
          id="s-cross-folder"
          className="s-text"
          value={c.folder}
          spellCheck={false}
          autoComplete="off"
          pickerTitle={t`Folder for matches`}
          onChange={(folder) => set({ folder })}
        />
      </SettingRow>
      {now && <CrossSeedProgress now={now} automatic={saved.crossSeed.automatic} />}
      {now && now.offers.length > 0 && (
        <CrossSeedMatches
          matches={now.offers}
          busy={busy}
          onAdd={(torrent, match) => void act(() => crossSeedApi.add(torrent, match))}
          onDismiss={(torrent, match) => void act(() => crossSeedApi.dismiss(torrent, match))}
        />
      )}
      {error && <p className="error-text">{said(error)}</p>}
    </SettingCard>
  );
}

/** How the search goes in this space. `automatic`: as saved on the server. */
export function CrossSeedProgress({ now, automatic }: { now: CrossSeedOverview; automatic: boolean }) {
  if (now.indexers > 0 && now.current === null && !automatic && now.offers.length === 0) return null;
  return (
    <div className="s-status cross-seed-progress">
      {now.indexers === 0 ? (
        <p>
          <Trans>This space has no indexers to search yet. Set up a search plugin on the Plugins page.</Trans>
        </p>
      ) : (
        <>
          {now.current !== null && (
            <p>
              <Trans>Searching for {ph({ name: now.current })}…</Trans>
            </p>
          )}
          {automatic && (
            <p className="muted">
              {now.left === 0
                ? t`Every finished torrent in this space has been searched for.`
                : plural({ count: now.left }, { one: "# finished torrent in this space is waiting to be searched for.", other: "# finished torrents in this space are waiting to be searched for." })}
            </p>
          )}
          {now.offers.length > 0 && <p>{plural({ count: now.offers.length }, { one: "# match to review:", other: "# matches to review:" })}</p>}
        </>
      )}
    </div>
  );
}
