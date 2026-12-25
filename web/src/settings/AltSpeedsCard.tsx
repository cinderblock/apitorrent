// Alternative speeds: the limits and their weekly schedule, saved with the page's Save bar,
// and below them whether they're on, with a button that switches them at once.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { AltSpeeds } from "../api/generated/AltSpeeds";
import type { AltSpeedsStatus } from "../api/generated/AltSpeedsStatus";
import type { SpeedPeriod } from "../api/generated/SpeedPeriod";
import { IconPlus, IconX } from "../components/Icons";
import { formatUtc } from "../format";
import { altSpeedsText, DAYS, formatMinutes, NEW_PERIOD, parseMinutes, periodNote, soon, toggleDay, zoneText } from "./altSpeeds";
import { RateInput, SettingCard, SettingRow, ToggleRow } from "./controls";
import type { DraftProps } from "./ServerSections";

const REFRESH_MS = 10_000;

export function AltSpeedsCard({ draft, saved, update, serverAdmin }: DraftProps) {
  const alt = draft.altSpeeds;
  const set = (patch: Partial<AltSpeeds>) => update({ altSpeeds: { ...alt, ...patch } });
  const { enabled, periods } = alt.schedule;
  // Switching them on uses the saved limits, not the ones typed above.
  const unsaved = alt.downloadRate !== saved.altSpeeds.downloadRate || alt.uploadRate !== saved.altSpeeds.uploadRate;
  const setPeriods = (next: SpeedPeriod[]) => set({ schedule: { enabled, periods: next } });

  const [status, setStatus] = useState<AltSpeedsStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const alive = useRef(true);
  const take = useCallback((s: AltSpeedsStatus) => {
    if (!alive.current) return;
    setStatus(s);
    setError(null);
  }, []);
  const fail = useCallback((e: unknown) => {
    if (alive.current) setError(e instanceof Error ? e.message : String(e));
  }, []);
  // Saving a new schedule can switch them, so read the state again then too.
  useEffect(() => {
    alive.current = true;
    const load = () => void api.stats().then((s) => take(s.altSpeeds), fail);
    load();
    const timer = setInterval(load, REFRESH_MS);
    return () => {
      alive.current = false;
      clearInterval(timer);
    };
  }, [saved, take, fail]);

  const change = (on: boolean) => {
    setBusy(true);
    void api
      .setAltSpeeds(on)
      .then(take, fail)
      .finally(() => alive.current && setBusy(false));
  };

  return (
    <SettingCard
      title={t`Alternative speed limits`}
      description={t`A second pair of limits that replaces the ones above, on a schedule or when you switch them on. Limits of spaces, groups, and torrents apply either way. Leave empty for no limit.`}
    >
      <SettingRow label={t`Download`} htmlFor="s-alt-down">
        <RateInput id="s-alt-down" value={alt.downloadRate} onChange={(downloadRate) => set({ downloadRate })} />
      </SettingRow>
      <SettingRow label={t`Upload`} htmlFor="s-alt-up">
        <RateInput id="s-alt-up" value={alt.uploadRate} onChange={(uploadRate) => set({ uploadRate })} />
      </SettingRow>
      <ToggleRow
        label={t`Use them on a schedule`}
        description={status ? zoneText(status, Date.now()) : undefined}
        checked={enabled}
        onChange={(on) => set({ schedule: { enabled: on, periods: on && periods.length === 0 ? [NEW_PERIOD] : periods } })}
      >
        <div className="s-periods">
          {periods.map((p, i) => (
            <PeriodRow
              key={i}
              period={p}
              onChange={(next) => setPeriods(periods.map((old, j) => (j === i ? next : old)))}
              onRemove={() => setPeriods(periods.filter((_, j) => j !== i))}
            />
          ))}
          <button type="button" className="s-period-add" onClick={() => setPeriods([...periods, NEW_PERIOD])}>
            <IconPlus size={13} /> <Trans>Add a time range</Trans>
          </button>
        </div>
      </ToggleRow>
      {(status || error) && (
        <div className="s-row">
          <div className="s-row-text" role="status">
            {status && (
              <>
                <div className="s-row-label"><Trans>Right now</Trans></div>
                <div className="s-row-desc">
                  {altSpeedsText(status, (ms) => soon(ms, Date.now(), true))}
                  {status.nextChangeAt !== null && <small> ({formatUtc(status.nextChangeAt)})</small>}
                  {status.held && ` · ${t`Switched by hand; the schedule takes over again at its next change.`}`}
                </div>
              </>
            )}
            {error && <div className="error-text">{said(error)}</div>}
          </div>
          {status && serverAdmin && (
            <div className="s-row-control">
              {unsaved && !status.on && <span className="muted"><Trans>Save first to use the new limits</Trans></span>}
              <button type="button" disabled={busy || (unsaved && !status.on)} onClick={() => change(!status.on)}>
                {status.on ? t`Turn alternative limits off` : t`Turn alternative limits on`}
              </button>
            </div>
          )}
        </div>
      )}
    </SettingCard>
  );
}

function PeriodRow({ period, onChange, onRemove }: { period: SpeedPeriod; onChange: (p: SpeedPeriod) => void; onRemove: () => void }) {
  const note = periodNote(period);
  return (
    <div className="s-period" role="group" aria-label={t`From ${{ start: formatMinutes(period.start) }} to ${{ end: formatMinutes(period.end) }}`}>
      <div className="s-days" role="group" aria-label={t`Days it starts on`}>
        {DAYS.map((d) => (
          <button
            key={d.day}
            type="button"
            className="s-day"
            aria-label={d.name}
            aria-pressed={period.days.includes(d.day)}
            onClick={() => onChange({ ...period, days: toggleDay(period.days, d.day) })}
          >
            {d.short}
          </button>
        ))}
      </div>
      <div className="s-period-times">
        <TimeInput label={t({ message: "From", context: "start time" })} value={period.start} onChange={(start) => onChange({ ...period, start })} />
        <span className="muted"><Trans>to</Trans></span>
        <TimeInput label={t`To`} value={period.end} onChange={(end) => onChange({ ...period, end })} />
        <button type="button" className="icon-btn" aria-label={t`Remove this time range`} onClick={onRemove}>
          <IconX size={14} />
        </button>
        {period.days.length === 0 ? <span className="error-text"><Trans>Pick a day</Trans></span> : note && <span className="muted">{note}</span>}
      </div>
    </div>
  );
}

/** A time of day, typed the way people write it; leaving it puts back the time it stands for. */
function TimeInput({ label, value, onChange }: { label: string; value: number; onChange: (minutes: number) => void }) {
  const [text, setText] = useState<string | null>(null);
  const bad = text !== null && parseMinutes(text) === null;
  return (
    <input
      type="text"
      className={`s-text s-time${bad ? " invalid" : ""}`}
      autoComplete="off"
      aria-label={label}
      aria-invalid={bad || undefined}
      value={text ?? formatMinutes(value)}
      onChange={(e) => {
        setText(e.target.value);
        const minutes = parseMinutes(e.target.value);
        if (minutes !== null) onChange(minutes);
      }}
      onBlur={() => setText(null)}
    />
  );
}
