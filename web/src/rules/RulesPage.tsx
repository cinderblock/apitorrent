// The Rules page (/rules): rules over release candidates (what sources offer), what each
// rule took, its "latest" alias, clean-up rules over the torrents here, and distribution
// channels.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useMemo, useState } from "react";

import { said } from "../i18n/said";
import { forwardArrow } from "../i18n/direction";
import type { AuthStatus } from "../api/generated/AuthStatus";
import type { DryRun } from "../api/generated/DryRun";
import type { RuleInfo } from "../api/generated/RuleInfo";
import type { StoredCandidate } from "../api/generated/StoredCandidate";
import { describeError } from "../auth/flow";
import { isDesktop } from "../desktop/bridge";
import { navigate } from "../router";
import { useWindowTitle } from "../windowTitle";
import { atLeast, useSpaceContext } from "../spaces/context";
import { rulesApi } from "./api";
import { ChannelsSection } from "./ChannelsSection";
import { describeCleanup, newCleanupRule } from "./cleanup";
import { CleanupEditor } from "./CleanupEditor";
import { CleanupLog, CleanupPreview } from "./CleanupPreview";
import { RuleEditor } from "./RuleEditor";
import { ITEM_STATE_TEXT, describeRule, newRule } from "./ruleForm";
import { When } from "./When";
import "./rules.css";

type Editing = { id: string | null; rule: RuleInfo["rule"] } | null;

export function RulesPage({ status }: { status: AuthStatus }) {
  useWindowTitle(t`Rules`);
  const [rules, setRules] = useState<RuleInfo[] | null>(null);
  const [candidates, setCandidates] = useState<StoredCandidate[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<Editing>(null);
  const [busy, setBusy] = useState(false);
  // What the caller may do in this space (the instance role, with an older daemon).
  const space = useSpaceContext();
  const mayWrite = space
    ? atLeast(space.current.role, "user")
    : status.authDisabled || (status.user !== null && status.user.role !== "viewer");
  const admin = space ? atLeast(space.current.role, "admin") : status.authDisabled || status.user?.role === "admin";

  const load = useCallback(async () => {
    try {
      const [r, c] = await Promise.all([rulesApi.rules(), rulesApi.candidates()]);
      setRules(r);
      setCandidates(c);
    } catch (e) {
      setError(describeError(e));
    }
  }, []);

  // Rules act in the background (torrents finish, aliases move), so keep the page fresh.
  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), 10_000);
    return () => clearInterval(timer);
  }, [load]);

  const sources = useMemo(() => {
    const counts = new Map<string, number>();
    for (const c of candidates) counts.set(c.source, (counts.get(c.source) ?? 0) + 1);
    return [...counts.entries()].sort(([a], [b]) => a.localeCompare(b));
  }, [candidates]);

  const act = async (f: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await f();
      await load();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };

  const saved = () => {
    setEditing(null);
    void load();
  };

  return (
    <div className="account rules-page">
      <header className="toolbar account-toolbar">
        {!isDesktop() && <h1 className="brand">apitorrent</h1>}
        <button type="button" className="link" onClick={() => navigate("/")}>
          <Trans>← Torrents</Trans>
        </button>
        <span className="spacer" />
        {mayWrite && (
          <>
            <button type="button" disabled={busy} onClick={() => void act(() => rulesApi.run())}>
              <Trans>Run rules now</Trans>
            </button>
            <button type="button" onClick={() => setEditing({ id: null, rule: newCleanupRule() })}>
              <Trans>New clean-up rule…</Trans>
            </button>
            <button type="button" className="primary" onClick={() => setEditing({ id: null, rule: newRule() })}>
              <Trans>New rule…</Trans>
            </button>
          </>
        )}
      </header>
      <section className="account-section">
        <h2><Trans>Rules</Trans></h2>
        <p className="muted">
          <Trans>
            Sources (plugins such as RSS feeds and Ubuntu releases, and channels this server follows) offer releases.
            A rule picks some, orders them by version, and keeps the latest as torrents: with a label, a folder and
            the files you want. When a newer release arrives, the rule does what you chose with the older one. Rules
            run every minute and whenever a source offers something new.
          </Trans>
        </p>
        <p className="muted">
          <Trans>
            A clean-up rule looks at the torrents you have instead: by ratio, time, tracker, label, size, or the space
            left on the drive. It pauses, labels, tags, or removes those that match, and shows you which ones before you
            turn it on.
          </Trans>
        </p>
        <p className="muted">
          {sources.length === 0
            ? t`No source has offered anything yet.`
            : t`Offered so far: ${{ sources: sources.map(([source, n]) => t`${n} from ${source}`).join(", ") }}.`}
        </p>
      </section>
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      {editing?.rule.cleanup && (
        <CleanupEditor
          key={editing.id ?? "new"}
          id={editing.id}
          initial={{ ...editing.rule, cleanup: editing.rule.cleanup }}
          onCancel={() => setEditing(null)}
          onSaved={saved}
        />
      )}
      {editing && !editing.rule.cleanup && (
        <RuleEditor
          key={editing.id ?? "new"}
          id={editing.id}
          initial={editing.rule}
          sources={sources.map(([s]) => s)}
          onCancel={() => setEditing(null)}
          onSaved={saved}
        />
      )}
      {rules?.length === 0 && !editing && <p className="account-section muted"><Trans>No rules yet.</Trans></p>}
      {rules?.map((r) => (
        <RuleCard
          key={r.id}
          rule={r}
          busy={busy}
          mayWrite={mayWrite}
          onEdit={() => setEditing({ id: r.id, rule: r.rule })}
          onToggle={() => void act(() => rulesApi.update(r.id, { ...r.rule, enabled: !r.rule.enabled }))}
          onDelete={() => void act(() => rulesApi.remove(r.id))}
        />
      ))}
      {admin && rules && <ChannelsSection rules={rules.filter((r) => !r.rule.cleanup)} />}
    </div>
  );
}

function RuleCard({
  rule: r,
  busy,
  mayWrite,
  onEdit,
  onToggle,
  onDelete,
}: {
  rule: RuleInfo;
  busy: boolean;
  mayWrite: boolean;
  onEdit: () => void;
  onToggle: () => void;
  onDelete: () => void;
}) {
  const [confirm, setConfirm] = useState(false);
  const [all, setAll] = useState(false);
  // What a clean-up rule matches, shown before it is turned on.
  const [preview, setPreview] = useState<DryRun | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const { cleanup } = r.rule;
  const look = async () => {
    setFailed(null);
    try {
      setPreview(await rulesApi.dryRun(r.rule, r.id));
    } catch (e) {
      setFailed(describeError(e));
    }
  };
  const items = all ? r.items : r.items.filter((i) => i.state === "active" || i.state === "failed");
  return (
    <section className="account-section rule-card">
      <div className="rule-head">
        <div>
          <strong dir="auto">{r.rule.name}</strong> {!r.rule.enabled && <span className="badge badge-warn"><Trans>off</Trans></span>}
          <p className="muted rule-summary">{cleanup ? describeCleanup(cleanup) : describeRule(r.rule)}</p>
        </div>
        {mayWrite && (
          <div className="actions">
            <button type="button" disabled={busy} onClick={onEdit}>
              <Trans>Change…</Trans>
            </button>
            {cleanup && !r.rule.enabled ? (
              <button type="button" disabled={busy || preview !== null} onClick={() => void look()}>
                <Trans>Turn on…</Trans>
              </button>
            ) : (
              <button type="button" disabled={busy} onClick={onToggle}>
                {r.rule.enabled ? t`Turn off` : t`Turn on`}
              </button>
            )}
            {confirm ? (
              <>
                <button type="button" className="danger" disabled={busy} onClick={onDelete}>
                  <Trans>Delete the rule</Trans>
                </button>
                <button type="button" onClick={() => setConfirm(false)}>
                  <Trans>Keep</Trans>
                </button>
              </>
            ) : (
              <button type="button" className="link" onClick={() => setConfirm(true)}>
                <Trans>Delete…</Trans>
              </button>
            )}
          </div>
        )}
      </div>
      {confirm && (
        <p className="muted">
          {cleanup ? <Trans>Changes it already made stay as they are.</Trans> : <Trans>Its torrents and its alias file stay.</Trans>}
        </p>
      )}
      {failed && (
        <p className="error-text" role="alert">
          {said(failed)}
        </p>
      )}
      {cleanup && preview && !r.rule.enabled && (
        <div className="rule-subform">
          <CleanupPreview dry={preview} action={cleanup.action} />
          <p className="muted"><Trans>Once it's on, it checks every minute, including torrents that match later.</Trans></p>
          <div className="actions start">
            <button
              type="button"
              className="primary"
              disabled={busy}
              onClick={() => {
                setPreview(null);
                onToggle();
              }}
            >
              <Trans>Turn on</Trans>
            </button>
            <button type="button" onClick={() => setPreview(null)}>
              <Trans>Leave it off</Trans>
            </button>
          </div>
        </div>
      )}
      <CleanupLog log={r.log ?? []} />
      {r.error && <p className="error-text">{said(r.error)}</p>}
      {r.alias && (
        <p className="rule-alias">
          <Trans>Latest: <code>{ph({ path: r.alias.path })}</code></Trans>{" "}
          {r.alias.file ? (
            <>
              {forwardArrow()} <bdi>{r.alias.file}</bdi>{" "}
              <span className="muted">
                ({r.alias.method === "hardLink" ? t`hard link` : t`copy`}
                {r.alias.updatedAt !== null && (
                  <>
                    , <When ms={r.alias.updatedAt} />
                  </>
                )}
                )
              </span>
            </>
          ) : (
            <span className="muted"><Trans>waiting for a completed release</Trans></span>
          )}
          {r.alias.error && <span className="error-text"> {said(r.alias.error)}</span>}
        </p>
      )}
      {r.items.length > 0 && (
        <table className="list">
          <thead>
            <tr>
              <th><Trans>Release</Trans></th>
              <th><Trans>Version</Trans></th>
              <th><Trans>State</Trans></th>
              <th><Trans>Taken</Trans></th>
            </tr>
          </thead>
          <tbody>
            {items.map((i) => (
              <tr key={`${i.source}\n${i.candidateId}`} className={`item-${i.state}`}>
                <td>
                  {i.title}
                  <div className="muted rule-source">{i.source}</div>
                </td>
                <td>{i.version ?? ""}</td>
                <td>
                  {ITEM_STATE_TEXT[i.state]}
                  {i.error && <div className="error-text">{said(i.error)}</div>}
                </td>
                <td>
                  <When ms={i.takenAt} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {r.items.length > items.length || all ? (
        <button type="button" className="link" onClick={() => setAll(!all)}>
          {all ? t`Show only what it keeps` : t`Show all ${{ count: r.items.length }}, superseded and removed too`}
        </button>
      ) : null}
    </section>
  );
}
