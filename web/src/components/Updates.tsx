// The daemon's own updates, for admins: a toolbar button when a new release is out, and
// an "Updates" section in Settings. The daemon checks GitHub's latest published release
// once a day; it installs only a build signed with apitorrent's key, never an older one.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";

import { said } from "../i18n/said";
import { ApiRequestError, api, updateApi } from "../api/client";
import type { UpdateSettings } from "../api/generated/UpdateSettings";
import type { UpdateStatus } from "../api/generated/UpdateStatus";
import { formatDateTime, formatUtc } from "../format";
import { Markdown } from "../markdown";
import { SettingCard, ToggleRow } from "../settings/controls";
import { IconUpdate } from "./Icons";
import { Tooltip } from "./Tooltip";

// One shared copy of the status, so the toolbar and Settings agree.
let current: UpdateStatus | null = null;
// The daemon answered that it has no updater (the desktop app's own core), or refused.
let unavailable = false;
const listeners = new Set<() => void>();
function publish(s: UpdateStatus | null): void {
  current = s;
  unavailable = s === null;
  for (const l of listeners) l();
}
function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}

/** Load the status now and every hour. `enabled`: only admins may ask. */
export function useUpdateStatus(enabled: boolean): UpdateStatus | null {
  useEffect(() => {
    if (!enabled) return;
    const load = () =>
      updateApi.status().then(publish, () => {
        // No updater (the desktop app's own core), or not allowed: show nothing.
        publish(null);
      });
    void load();
    const timer = window.setInterval(() => void load(), 60 * 60 * 1000);
    return () => window.clearInterval(timer);
  }, [enabled]);
  return useSyncExternalStore(subscribe, () => current);
}

function message(e: unknown): string {
  return e instanceof ApiRequestError || e instanceof Error ? e.message : String(e);
}

/** How often to look while an installed update waits for its restart. */
const LOOK_MS = 5000;
/** How long the server may take to come back. */
const BACK_MS = 5 * 60 * 1000;

/** From the install on: follow the wait and the restart, and reload when the new version answers. */
function useRestart(status: UpdateStatus): { restarting: boolean; late: boolean } {
  const going = status.waiting !== null || status.phase === "restarting";
  const { currentVersion } = status;
  // The server doesn't answer: it is restarting, since this time.
  const [downSince, setDownSince] = useState<number | null>(null);
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!going) return;
    let over = false;
    let down: number | null = null;
    const look = async () => {
      let restarting = false;
      try {
        const info = await api.info();
        if (over) return;
        if (info.version !== currentVersion) {
          window.location.reload();
          return;
        }
        const now = await updateApi.status();
        if (over) return;
        publish(now);
        restarting = now.phase === "restarting";
      } catch {
        restarting = true;
      }
      if (over) return;
      down = restarting ? (down ?? Date.now()) : null;
      setDownSince(down);
      setLate(down !== null && Date.now() - down > BACK_MS);
      timer = window.setTimeout(() => void look(), LOOK_MS);
    };
    let timer = window.setTimeout(() => void look(), LOOK_MS);
    return () => {
      over = true;
      window.clearTimeout(timer);
    };
  }, [going, currentVersion]);
  return { restarting: status.phase === "restarting" || (going && downSince !== null), late };
}

/** What an installed update waits for. */
export function WaitingNote({ inUse }: { inUse: boolean }) {
  return inUse ? (
    <>
      <p role="status"><strong><Trans>Update ready, waiting for playback to finish</Trans></strong></p>
      <p className="hint muted">
        <Trans>
          Someone is watching or downloading a file from this server. The server restarts automatically once nobody has watched or
          downloaded a file from it for 10 minutes. After 24 hours of waiting, it restarts as soon as no files are being sent. Restarting
          now interrupts anyone who is watching or downloading.
        </Trans>
      </p>
    </>
  ) : (
    <>
      <p role="status"><strong><Trans>Update ready, restarting soon</Trans></strong></p>
      <p className="hint muted">
        <Trans>
          Nobody is watching or downloading a file from this server right now. If it stays that way, the server restarts automatically
          within 10 minutes.
        </Trans>
      </p>
    </>
  );
}

function When({ ms }: { ms: number }) {
  return (
    <>
      <time>{formatDateTime(ms)}</time> <small className="muted">{formatUtc(ms)}</small>
    </>
  );
}

/** What's available, and the install button. */
function UpdateDetails({ status }: { status: UpdateStatus }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { restarting, late } = useRestart(status);
  const latest = status.latest;

  async function run(action: () => Promise<UpdateStatus>) {
    setBusy(true);
    setError(null);
    try {
      publish(await action());
    } catch (e) {
      setError(message(e));
      updateApi.status().then(publish, () => {});
    } finally {
      setBusy(false);
    }
  }

  if (!latest) return null;
  return (
    <div className="update-details">
      <p>
        <Trans><strong>apitorrent {ph({ version: latest.version })}</strong> is available. This server runs {ph({ currentVersion: status.currentVersion })}.</Trans>
        {latest.publishedMs != null && (
          <>
            {" "}<Trans>Released <When ms={latest.publishedMs} />.</Trans>
          </>
        )}{" "}
        <a href={latest.url} target="_blank" rel="noreferrer noopener">
          <Trans>Release notes</Trans>
        </a>
      </p>
      {latest.notes && <Markdown className="update-notes" text={latest.notes} />}
      {restarting ? (
        <>
          <p role="status"><strong><Trans>Restarting…</Trans></strong></p>
          <p className="hint muted"><Trans>The page reloads when the new version answers.</Trans></p>
          {late && <p className="error-text"><Trans>The daemon hasn&apos;t come back as the new version after 5 minutes. Check its log.</Trans></p>}
        </>
      ) : status.waiting ? (
        <>
          <WaitingNote inUse={status.waiting.inUse} />
          <button type="button" disabled={busy} onClick={() => void run(updateApi.restart)}>
            <Trans>Restart now</Trans>
          </button>
        </>
      ) : status.installsEnabled ? (
        <button type="button" className="primary" disabled={busy} onClick={() => void run(updateApi.install)}>
          {busy ? t`Downloading and verifying…` : t`Install and restart`}
        </button>
      ) : (
        <p className="hint muted">
          <Trans>This build can&apos;t install updates: {ph({ reason: status.installsDisabledReason ?? "" })}. Update it the way it was installed.</Trans>
        </p>
      )}
      {error && <p className="error-text">{said(error)}</p>}
    </div>
  );
}

/** A toolbar button for admins while a newer release exists. */
export function UpdateButton({ isAdmin }: { isAdmin: boolean }) {
  const status = useUpdateStatus(isAdmin);
  const [open, setOpen] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    if (open) dialog.current?.showModal();
  }, [open]);
  if (!status?.available || !status.latest) return null;
  return (
    <>
      <Tooltip label={t`Update available: ${{ version: status.latest.version }}`} disabled={open}>
        <button
          type="button"
          className="icon-btn update-button"
          aria-label={t`Update to ${{ version: status.latest.version }}`}
          onClick={() => setOpen(true)}
        >
          <IconUpdate />
        </button>
      </Tooltip>
      {open && (
        <dialog ref={dialog} className="dialog" onClose={() => setOpen(false)} aria-labelledby="update-title">
          <h2 id="update-title"><Trans>Update available</Trans></h2>
          <UpdateDetails status={status} />
          <div className="actions">
            <button type="button" onClick={() => dialog.current?.close()}>
              <Trans>Close</Trans>
            </button>
          </div>
        </dialog>
      )}
    </>
  );
}

/** Settings → Updates (admins). Acts at once, apart from the page's Save. */
export function UpdatesSection() {
  const status = useUpdateStatus(true);
  const missing = useSyncExternalStore(subscribe, () => unavailable);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!status) {
    return <SettingCard>{missing ? <p className="muted"><Trans>This server can&apos;t check for updates itself. Update it the way it was installed.</Trans></p> : <p className="muted"><Trans>Loading…</Trans></p>}</SettingCard>;
  }

  async function check() {
    setChecking(true);
    setError(null);
    try {
      publish(await updateApi.check());
    } catch (e) {
      setError(message(e));
    } finally {
      setChecking(false);
    }
  }

  async function set(patch: Partial<UpdateSettings>) {
    if (!status) return;
    setError(null);
    try {
      publish(await updateApi.setSettings({ ...status.settings, ...patch }));
    } catch (e) {
      setError(message(e));
    }
  }

  return (
    <>
      <SettingCard
        title={`apitorrent ${status.currentVersion}`}
        description={
          <>
            {status.available ? t`A newer release is out.` : status.latest ? t`Up to date.` : t`Not checked yet.`}
            {status.checkedMs != null && (
              <>
                {" "}<Trans>Last checked <When ms={status.checkedMs} />.</Trans>
              </>
            )}
          </>
        }
        footer={
          <div className="s-inline">
            <button type="button" disabled={checking} onClick={() => void check()}>
              {checking ? t`Checking…` : t`Check now`}
            </button>
            {status.lastError && <span className="error-text">{said(status.lastError)}</span>}
            {error && <span className="error-text">{said(error)}</span>}
          </div>
        }
      >
        {status.available && <UpdateDetails status={status} />}
      </SettingCard>
      <SettingCard
        title={t`Automatic updates`}
        description={
          <>
            <Trans>
              Only releases signed with apitorrent&apos;s update key install, and never an older version. Otherwise install from here, or with{" "}
              <code>apitorrentd update</code>. These save at once.
            </Trans>
          </>
        }
      >
        <ToggleRow label={t`Check for a new release once a day`} checked={status.settings.checkDaily} onChange={(checkDaily) => void set({ checkDaily })} />
        <ToggleRow
          label={t`Install new releases automatically, and restart`}
          description={status.installsEnabled ? t`The restart waits until nobody is watching or downloading a file from this server. Torrents don't delay it, and urgent security fixes don't wait.` : t`This build can't install updates: ${{ reason: status.installsDisabledReason ?? "" }}.`}
          checked={status.settings.autoInstall}
          disabled={!status.installsEnabled}
          onChange={(autoInstall) => void set({ autoInstall })}
        />
      </SettingCard>
    </>
  );
}
