import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import type { SeedLimitAction } from "../api/generated/SeedLimitAction";
import type { SeedLimits } from "../api/generated/SeedLimits";
import { capitalized, listOr } from "../i18n/list";

export const NO_SEED_LIMITS: SeedLimits = { ratio: 0, seedMinutes: 0, idleMinutes: 0, action: "pause" };

/** The whole sentence for each action, after when it happens ("Ratio 2"). */
const THEN: Record<SeedLimitAction, (at: string) => string> = {
  pause: (at) => t`${at}, then pause`,
  remove: (at) => t`${at}, then remove it (files stay)`,
  removeWithData: (at) => t`${at}, then remove it and its files`,
};

/** To a tenth of an hour. */
function hours(minutes: number): number {
  return Math.round(minutes / 6) / 10;
}

/** "Ratio 2 or 48 hours of seeding, then pause", or "No limits". */
export function describeSeedLimits(l: SeedLimits): string {
  const parts: string[] = [];
  if (l.ratio > 0) parts.push(t`ratio ${{ ratio: l.ratio }}`);
  if (l.seedMinutes > 0) parts.push(plural(ph({ hours: hours(l.seedMinutes) }), { one: "# hour of seeding", other: "# hours of seeding" }));
  if (l.idleMinutes > 0) {
    parts.push(plural(ph({ hours: hours(l.idleMinutes) }), { one: "# hour without an upload", other: "# hours without an upload" }));
  }
  if (parts.length === 0) return t`No limits: seeds for ever`;
  return THEN[l.action](capitalized(listOr(parts)));
}

/** "3 h 12 min" */
export function formatSeedingTime(secs: number): string {
  const m = Math.floor(secs / 60);
  if (m < 60) return t`${m} min`;
  const h = Math.floor(m / 60);
  return h < 48 ? t`${h} h ${{ minutes: m % 60 }} min` : t`${{ days: Math.floor(h / 24) }} days ${{ hours: h % 24 }} h`;
}

/** Ratio, seeding time, idle time, and action, for the settings, a group or one torrent. */
export function SeedLimitsFields({ value, onChange, idPrefix }: { value: SeedLimits; onChange: (v: SeedLimits) => void; idPrefix: string }) {
  return (
    <div className="seed-limits">
      <label className="field">
        <span>
          <Trans>Ratio <span className="muted">(0 is none)</span></Trans>
        </span>
        <input
          id={`${idPrefix}-ratio`}
          type="number"
          min={0}
          step={0.1}
          inputMode="decimal"
          value={value.ratio === 0 ? "" : value.ratio}
          placeholder="0"
          onChange={(e) => onChange({ ...value, ratio: Math.max(0, Number(e.target.value) || 0) })}
        />
      </label>
      <label className="field">
        <span>
          <Trans>Seeding hours <span className="muted">(0 is none)</span></Trans>
        </span>
        <input
          id={`${idPrefix}-hours`}
          type="number"
          min={0}
          step={0.5}
          inputMode="decimal"
          value={value.seedMinutes === 0 ? "" : hours(value.seedMinutes)}
          placeholder="0"
          onChange={(e) => onChange({ ...value, seedMinutes: Math.max(0, Math.round((Number(e.target.value) || 0) * 60)) })}
        />
      </label>
      <label className="field">
        <span>
          <Trans>Hours without an upload <span className="muted">(0 is none)</span></Trans>
        </span>
        <input
          id={`${idPrefix}-idle`}
          type="number"
          min={0}
          step={0.5}
          inputMode="decimal"
          value={value.idleMinutes === 0 ? "" : hours(value.idleMinutes)}
          placeholder="0"
          onChange={(e) => onChange({ ...value, idleMinutes: Math.max(0, Math.round((Number(e.target.value) || 0) * 60)) })}
        />
      </label>
      <label className="field">
        <span><Trans>Then</Trans></span>
        <select id={`${idPrefix}-action`} value={value.action} onChange={(e) => onChange({ ...value, action: e.target.value as SeedLimitAction })}>
          <option value="pause"><Trans>Pause</Trans></option>
          <option value="remove"><Trans>Remove it, keep the files</Trans></option>
          <option value="removeWithData"><Trans>Remove it and its files</Trans></option>
        </select>
      </label>
    </div>
  );
}
