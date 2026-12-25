// The blocklist: its source and refresh interval, saved with the page's Save bar, and below
// them how the list in force is doing, with a button that refreshes it at once.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { BlocklistSettings } from "../api/generated/BlocklistSettings";
import type { BlocklistStatus } from "../api/generated/BlocklistStatus";
import { formatDateTime } from "../format";
import { blocklistLines } from "./blocklist";
import { AmountInput, SettingCard, SettingRow, ToggleRow } from "./controls";
import type { DraftProps } from "./ServerSections";

/** How often the status is read: while a refresh is under way, and otherwise. */
const BUSY_MS = 1000;
const IDLE_MS = 15_000;

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export function BlocklistCard({ draft, saved, update, serverAdmin }: DraftProps) {
  const b = draft.blocklist;
  const set = (patch: Partial<BlocklistSettings>) => update({ blocklist: { ...b, ...patch } });
  return (
    <SettingCard
      title={t`Blocklist`}
      description={t`Block peer connections to and from the IP addresses on a list. If a refresh fails, the last good list stays in use.`}
    >
      <ToggleRow label={t`Use a blocklist`} checked={b.enabled} onChange={(enabled) => set({ enabled })}>
        <SettingRow label={t`File or URL`} description={t`P2P, DAT, or CIDR lines. Plain, .gz, or .zip. A file is a full path on the server.`} htmlFor="s-bl-source" wide>
          <input
            id="s-bl-source"
            type="text"
            className="s-text"
            autoComplete="off"
            spellCheck={false}
            value={b.source}
            placeholder={t`https://… or /path/on/the/server`}
            onChange={(e) => set({ source: e.target.value })}
          />
        </SettingRow>
        <SettingRow label={t`Refresh every`} description={t`Empty: only when the source changes, or you press Refresh now`} htmlFor="s-bl-hours">
          <AmountInput id="s-bl-hours" value={b.refreshHours} unit={t`hours`} placeholder={t`Never`} onChange={(refreshHours) => set({ refreshHours })} />
        </SettingRow>
      </ToggleRow>
      <BlocklistState saved={saved.blocklist} unsaved={JSON.stringify(saved.blocklist) !== JSON.stringify(b)} mayRefresh={serverAdmin} />
    </SettingCard>
  );
}

function BlocklistState({ saved, unsaved, mayRefresh }: { saved: BlocklistSettings; unsaved: boolean; mayRefresh: boolean }) {
  const [status, setStatus] = useState<BlocklistStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const alive = useRef(true);
  const take = useCallback((s: BlocklistStatus) => {
    if (!alive.current) return;
    setStatus(s);
    setError(null);
  }, []);
  const fail = useCallback((e: unknown) => {
    if (alive.current) setError(message(e));
  }, []);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  // Saving a new source starts a refresh, so read the status again then too.
  const busy = status?.refreshing ?? false;
  useEffect(() => {
    const load = () => void api.blocklist().then(take, fail);
    load();
    const timer = setInterval(load, busy ? BUSY_MS : IDLE_MS);
    return () => clearInterval(timer);
  }, [saved, busy, take, fail]);

  if (!status) return error ? <p className="error-text">{said(error)}</p> : null;
  const { text, problem } = blocklistLines(status, saved.enabled, formatDateTime);
  if (!saved.enabled && text.length === 0) return null;
  return (
    <div className="s-row s-state">
      <div className="s-row-text" role="status">
        {problem && <div className="error-text">{said(problem)}</div>}
        {text.map((line) => (
          <div key={line} className="s-row-desc">
            {line}
          </div>
        ))}
        {error && <div className="error-text">{said(error)}</div>}
      </div>
      {saved.enabled && mayRefresh && (
        <div className="s-row-control">
          {unsaved && <span className="muted"><Trans>Save first to use the new settings</Trans></span>}
          <button type="button" disabled={busy || unsaved} onClick={() => void api.refreshBlocklist().then(take, fail)}>
            {busy ? t`Refreshing…` : t`Refresh now`}
          </button>
        </div>
      )}
    </div>
  );
}
