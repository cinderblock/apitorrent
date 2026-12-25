// The details of a download that isn't a torrent, where a torrent's would be.

import { ph, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { DownloadSummary } from "../api/generated/DownloadSummary";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { describeError } from "../auth/flow";
import { PathActions } from "../desktop/PathActions";
import { formatBytes, formatPercent, formatRate, stateLabel } from "../format";
import { RateInput } from "../settings/controls";
import { loadDetailHeight } from "../state/detailHeight";
import { CopyableValue } from "./CopyableValue";
import { LabelEditor, Row, TagsEditor, When } from "./DetailPane";
import { NO_SERVER_LOGIN, ServerLoginFields, serverLoginOf } from "./ServerLoginFields";
import { copyText, showToast } from "./Toast";
import { WebLink } from "./WebLink";

/** Why a download stopped, with what can be done about it. */
function Problem({ d, readOnly }: { d: DownloadSummary; readOnly: boolean }) {
  const [draft, setDraft] = useState(NO_SERVER_LOGIN);
  const [save, setSave] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [password, setPassword] = useState("");
  const login = serverLoginOf(draft);
  const asksPassword = d.problem === "needsPassword";
  const run = (f: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    f()
      .catch((e: unknown) => setError(describeError(e)))
      .finally(() => setBusy(false));
  };
  return (
    <form
      className="banner-elsewhere"
      role="status"
      onSubmit={(e) => {
        e.preventDefault();
        if (asksPassword) run(() => api.setDownloadPassword(d.id, password));
        else if (login) run(() => api.signInDownload(d.id, { login, save }));
      }}
    >
      <p>
        {d.problem === "needsLogin" ? (
          <Trans>Credentials for this download are missing or no longer work.</Trans>
        ) : asksPassword ? (
          <Trans>The archives in this post need a password. No saved or entered password works.</Trans>
        ) : (
          d.message
        )}
      </p>
      {!readOnly && d.problem === "needsLogin" ? (
        <>
          <ServerLoginFields draft={draft} onChange={setDraft} disabled={busy} />
          <label className="check">
            <input type="checkbox" checked={save} disabled={busy} onChange={(e) => setSave(e.target.checked)} />
            <Trans>Save credentials for {ph({ host: d.host })}</Trans>
          </label>
          <button type="submit" className="primary" disabled={busy || login === null}>
            <Trans>Sign in and download</Trans>
          </button>
        </>
      ) : !readOnly && asksPassword ? (
        <>
          <input
            type="password"
            aria-label={tr`Password for the archives`}
            placeholder={tr`Password`}
            value={password}
            autoComplete="off"
            disabled={busy}
            onChange={(e) => setPassword(e.target.value)}
          />
          <button type="submit" className="primary" disabled={busy || password === ""}>
            <Trans>Unpack</Trans>
          </button>
        </>
      ) : (
        !readOnly && (
          <button type="button" disabled={busy} onClick={() => run(() => api.resumeDownload(d.id, false))}>
            <Trans>Try again</Trans>
          </button>
        )
      )}
      {error && <p className="error-text">{said(error)}</p>}
    </form>
  );
}

function LimitEditor({ d, readOnly }: { d: DownloadSummary; readOnly: boolean }) {
  const [rate, setRate] = useState(d.rateLimit);
  if (readOnly) return d.rateLimit > 0 ? formatRate(d.rateLimit) : <span className="muted"><Trans>none</Trans></span>;
  return (
    <form
      className="inline-edit"
      onSubmit={(e) => {
        e.preventDefault();
        api.editDownload(d.id, { rateLimit: rate }).catch((err: unknown) => showToast(describeError(err) ?? "", "err"));
      }}
    >
      <RateInput label={tr`Speed limit`} value={rate} onChange={setRate} />
      {rate !== d.rateLimit && <button type="submit"><Trans>Save</Trans></button>}
    </form>
  );
}

export function DownloadDetail({
  row,
  download: d,
  sheet = false,
  readOnly,
  onClose,
}: {
  row: TorrentSummary;
  download: DownloadSummary;
  /** On a phone, where the details cover the screen. */
  sheet?: boolean;
  readOnly: boolean;
  onClose: () => void;
}) {
  const [height] = useState(loadDetailHeight);
  const done = formatBytes(d.done);
  // The row's progress is that of the step it is at.
  const step = d.stepDone == null ? stateLabel(row) : `${stateLabel(row)} (${formatPercent(d.stepDone)})`;
  const copyLink = () => {
    api.downloadLink(d.id).then(
      ({ url }) => copyText(url, tr`link`),
      (e: unknown) => showToast(tr`Couldn't copy the link: ${{ error: describeError(e) ?? "" }}`, "err"),
    );
  };
  return (
    <section className={`detail ${sheet ? "detail-sheet" : ""}`} style={sheet ? undefined : { height }} aria-label={tr`Details of ${{ name: d.name }}`}>
      {sheet ? (
        <div className="sheet-head">
          <button type="button" onClick={onClose}>
            <Trans>← Back</Trans>
          </button>
          <span className="sheet-title" dir="auto">{d.name}</span>
        </div>
      ) : (
        <div className="tabs">
          <span className="tab active"><Trans>General</Trans></span>
          <span className="tabs-actions">
            <button type="button" className="tabs-action" aria-label={tr`Close details`} onClick={onClose}>
              ✕
            </button>
          </span>
        </div>
      )}
      <div className="tab-body">
        {d.state === "error" && <Problem key={d.id} d={d} readOnly={readOnly} />}
        <dl className="facts">
          <Row label={tr`Name`} value={<bdi>{d.name}</bdi>} />
          <Row label={tr`Status`} value={d.state !== "error" && d.message ? `${step}: ${d.message}` : step} />
          <Row label={tr`Size`} value={d.size === null ? tr`Unknown` : formatBytes(d.size)} />
          <Row label={tr`Downloaded`} value={!d.size || d.state === "complete" ? done : `${done} (${formatPercent(Math.min(1, d.done / d.size))})`} />
          <Row
            label={tr`Source`}
            value={
              <>
                {d.kind === "usenet" ? <Trans>Usenet</Trans> : d.host}{" "}
                {!readOnly && d.kind !== "usenet" && (
                  <button type="button" className="link" onClick={copyLink}>
                    <Trans>Copy link</Trans>
                  </button>
                )}
              </>
            }
          />
          <Row
            label={tr`Save path`}
            value={
              <>
                <CopyableValue value={d.savePath} what={tr`save path`} openFolder />
                <WebLink savePath={d.savePath} dir>
                  <Trans>Browse</Trans>
                </WebLink>
                {d.state === "complete" && <PathActions savePath={d.savePath} file={d.name} explain />}
              </>
            }
          />
          <Row label={tr`Label`} value={<LabelEditor id={row.id} label={d.label} readOnly={readOnly} />} />
          <Row label={tr`Tags`} value={<TagsEditor key={d.id} id={row.id} tags={d.tags} readOnly={readOnly} />} />
          {d.state !== "complete" && (
            <>
              <Row label={tr`Speed limit`} value={<LimitEditor key={`${d.id}-${d.rateLimit}`} d={d} readOnly={readOnly} />} />
              <Row
                label={tr`Queue`}
                value={
                  d.forced
                    ? tr`Position ${{ number: d.queuePosition + 1 }}, force started: it ignores the queue's limits`
                    : tr`Position ${{ number: d.queuePosition + 1 }}`
                }
              />
            </>
          )}
          <Row label={tr`Added`} value={<When ms={d.addedAt} />} />
          {d.completedAt !== null && <Row label={tr`Completed`} value={<When ms={d.completedAt} />} />}
        </dl>
      </div>
    </section>
  );
}
