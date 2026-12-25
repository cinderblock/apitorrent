import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { AltSpeeds } from "../api/generated/AltSpeeds";
import type { AltSpeedsStatus } from "../api/generated/AltSpeedsStatus";
import { formatDateTime, formatUtc } from "../format";
import { navigate, onAppLink } from "../router";
import { RateInput } from "../settings/controls";
import { settingsPath } from "../settings/model";
import { withPrefix } from "../spaces/prefix";

type Limits = Pick<AltSpeeds, "downloadRate" | "uploadRate">;

/** What was pressed: Save, Save and turn on, or the schedule's switch. */
type Saving = "limits" | "limitsOn" | "schedule";

/** Change the saved alternative speeds. The settings are saved whole, so it reads them first. */
async function saveAltSpeeds(change: (now: AltSpeeds) => AltSpeeds): Promise<void> {
  const settings = await api.settings();
  await api.saveSettings({ ...settings, altSpeeds: change(settings.altSpeeds) });
}

/**
 * The quick settings of the alternative speed limits, in the status bar's panel: the switch,
 * the two limits, and whether the schedule is followed, if there is one. Switches act at once;
 * the limits wait for Save. The schedule's times are on the settings page, which it links to.
 *
 * `hasSchedule`: there are times to follow, whether or not they're followed now.
 */
export function AltSpeedsPanel({
  status,
  busy,
  hasSchedule,
  loadError = null,
  onSwitch,
  onChanged,
  onDirty,
  onClose,
}: {
  status: AltSpeedsStatus;
  busy: boolean;
  hasSchedule: boolean;
  /** Why it isn't known whether there's a schedule. */
  loadError?: string | null;
  onSwitch: (on: boolean) => Promise<void>;
  /** Something was saved: read the status again. */
  onChanged: () => Promise<void>;
  /** Whether there are limits typed and not saved. */
  onDirty: (dirty: boolean) => void;
  onClose: () => void;
}) {
  const id = useId();
  const form = useRef<HTMLFormElement>(null);
  const [draft, setDraft] = useState<Limits | null>(null);
  const [saving, setSaving] = useState<Saving | null>(null);
  const [error, setError] = useState<{ at: "limits" | "schedule"; text: string } | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const limits: Limits = draft ?? status;
  const dirty = limits.downloadRate !== status.downloadRate || limits.uploadRate !== status.uploadRate;
  const edit = (patch: Partial<Limits>) => {
    setError(null);
    setDraft({ downloadRate: limits.downloadRate, uploadRate: limits.uploadRate, ...patch });
  };
  useEffect(() => {
    onDirty(dirty);
    return () => onDirty(false);
  }, [dirty, onDirty]);

  const save = async (what: Saving, change: (now: AltSpeeds) => AltSpeeds): Promise<boolean> => {
    setSaving(what);
    setError(null);
    try {
      await saveAltSpeeds(change);
      if (what === "limitsOn") await onSwitch(true);
      await onChanged();
      return true;
    } catch (e) {
      const error = e instanceof Error ? e.message : String(e);
      if (alive.current) setError({ at: what === "schedule" ? "schedule" : "limits", text: t`Couldn't save: ${error}` });
      return false;
    } finally {
      if (alive.current) setSaving(null);
    }
  };
  const saveLimits = async (turnOn: boolean) => {
    // Something that isn't a number reads as no limit: never save that by accident.
    const bad = form.current?.querySelector<HTMLInputElement>('input[aria-invalid="true"]');
    if (bad) {
      setError({ at: "limits", text: t`Enter a number, or leave it empty for no limit.` });
      bad.focus();
      return;
    }
    if (saving || !dirty) return;
    // The buttons go once it's saved; the focus stays in the panel, which stays open for it.
    form.current?.closest<HTMLElement>('[role="dialog"]')?.focus();
    if ((await save(turnOn ? "limitsOn" : "limits", (now) => ({ ...now, ...limits }))) && alive.current) {
      // Anything typed since then is a new edit.
      setDraft((d) => (d === draft ? null : d));
    }
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    void saveLimits(false);
  };

  const settings = settingsPath("transfers");
  const working = busy || saving !== null;
  const problem = (text: ReactNode) => (
    <p className="error-text" role="alert">
      {said(text)}
    </p>
  );
  return (
    <form ref={form} className="alt-panel" onSubmit={submit}>
      <div className="alt-panel-part">
        <div className="alt-panel-row">
          <label className="alt-panel-title" htmlFor={`${id}-on`}>
            <Trans>Alternative speed limits</Trans>
          </label>
          <input
            id={`${id}-on`}
            type="checkbox"
            role="switch"
            className="s-switch"
            checked={status.on}
            disabled={working}
            onChange={(e) => void onSwitch(e.target.checked)}
          />
        </div>
        <p className="muted">
          {status.differs ? <Trans>Used in place of the usual limits, for the whole server.</Trans> : <Trans>Same as the usual limits right now.</Trans>}
        </p>
      </div>
      <div className="alt-panel-row">
        <label htmlFor={`${id}-down`}>
          <Trans>Download</Trans>
        </label>
        <RateInput id={`${id}-down`} value={limits.downloadRate} onChange={(downloadRate) => edit({ downloadRate })} />
      </div>
      <div className="alt-panel-row">
        <label htmlFor={`${id}-up`}>
          <Trans>Upload</Trans>
        </label>
        <RateInput id={`${id}-up`} value={limits.uploadRate} onChange={(uploadRate) => edit({ uploadRate })} />
      </div>
      {dirty && (
        <div className="alt-panel-actions">
          {!status.on && (
            <button type="button" disabled={working} onClick={() => void saveLimits(true)}>
              {saving === "limitsOn" ? <Trans>Saving…</Trans> : <Trans>Save and turn on</Trans>}
            </button>
          )}
          <button type="submit" className="primary" disabled={working}>
            {saving === "limits" ? <Trans>Saving…</Trans> : <Trans>Save</Trans>}
          </button>
        </div>
      )}
      {error?.at === "limits" && problem(error.text)}
      {(hasSchedule || status.scheduled) && (
        <div className="alt-panel-part alt-panel-section">
          <div className="alt-panel-row">
            <label htmlFor={`${id}-plan`}>
              <Trans>Use them on a schedule</Trans>
            </label>
            <input
              id={`${id}-plan`}
              type="checkbox"
              role="switch"
              className="s-switch"
              checked={status.scheduled}
              disabled={working}
              onChange={(e) => {
                const enabled = e.target.checked;
                void save("schedule", (now) => ({ ...now, schedule: { ...now.schedule, enabled } }));
              }}
            />
          </div>
          {status.nextChangeAt !== null && <NextChange status={status} at={status.nextChangeAt} />}
          {error?.at === "schedule" && problem(error.text)}
        </div>
      )}
      {loadError !== null && problem(<Trans>Couldn't load the schedule: {loadError}</Trans>)}
      <a
        className="alt-panel-more alt-panel-section"
        href={withPrefix(typeof location === "undefined" ? "/" : location.pathname, settings)}
        onClick={(e) =>
          onAppLink(e, () => {
            onClose();
            navigate(settings);
          })
        }
      >
        <Trans>All speed settings</Trans>
      </a>
    </form>
  );
}

/** When the schedule next acts, and what that means for a switch by hand. */
function NextChange({ status, at }: { status: AltSpeedsStatus; at: number }) {
  return (
    <p className="muted">
      {status.held && (
        <>
          <Trans>Switched by hand.</Trans>{" "}
        </>
      )}
      {status.on ? (
        <Trans>
          Scheduled to turn off: {ph({ at: formatDateTime(at) })} <small>({ph({ utc: formatUtc(at) })})</small>.
        </Trans>
      ) : (
        <Trans>
          Scheduled to turn on: {ph({ at: formatDateTime(at) })} <small>({ph({ utc: formatUtc(at) })})</small>.
        </Trans>
      )}
      {!status.held && (
        <>
          {" "}
          <Trans>Switching by hand lasts until then.</Trans>
        </>
      )}
    </p>
  );
}
