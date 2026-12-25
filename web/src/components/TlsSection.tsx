import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { TlsCertificateSource } from "../api/generated/TlsCertificateSource";
import type { TlsStatus } from "../api/generated/TlsStatus";
import { formatDateTime } from "../format";
import { SettingCard } from "../settings/controls";
import { CopyableValue } from "./CopyableValue";

const SOURCE: Record<TlsCertificateSource, string> = {
  provided: t`your own certificate (reloaded when the files change)`,
  selfSigned: t`a self-signed certificate`,
  acme: t`a certificate from ACME (renewed automatically)`,
};

/** HTTPS as the server sees it: the certificate, its pairing code, and ACME progress. */
export function TlsSection() {
  const [status, setStatus] = useState<TlsStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api.tls().then(setStatus, (e: unknown) => setError(e instanceof Error ? e.message : String(e)));
  }, []);

  if (error) return <SettingCard><p className="error-text">{said(error)}</p></SettingCard>;
  if (!status) return <SettingCard><p className="muted"><Trans>Loading…</Trans></p></SettingCard>;
  if (!status.enabled) {
    return (
      <SettingCard title={t`Not served here`}>
        <p className="muted">
          <Trans>
            The server doesn&apos;t serve HTTPS itself. If you reach it through a TLS reverse proxy, that&apos;s expected. Otherwise see &quot;Built-in
            HTTPS&quot; in the README (<code>--tls-cert</code>, <code>--acme-domain</code> or <code>--tls-self-signed</code>).
          </Trans>
        </p>
      </SettingCard>
    );
  }
  return (
    <>
      <SettingCard title={t`Certificate`}>
        {!status.certificate && <p className="muted"><Trans>Waiting for the first certificate from ACME.</Trans></p>}
        {status.certificate && (
          <dl className="facts">
            <dt><Trans>Serving</Trans></dt>
            <dd>{SOURCE[status.certificate.source]}</dd>
            <dt><Trans>Names</Trans></dt>
            <dd>{[...status.certificate.dnsNames, ...status.certificate.ipAddresses].join(", ") || t`none`}</dd>
            <dt><Trans>Valid until</Trans></dt>
            <dd>{formatDateTime(status.certificate.notAfterMs)}</dd>
            <dt><Trans>Pairing code</Trans></dt>
            <dd>
              <CopyableValue value={status.certificate.pairingCode} what={t`pairing code`} valueClassName="key" />
              <div className="muted"><Trans>The desktop app and CLI show this code for the key they see. Pair only if the two match.</Trans></div>
            </dd>
          </dl>
        )}
      </SettingCard>
      {status.acme && (
        <SettingCard title={t`ACME`}>
          <dl className="facts">
            <dt><Trans>Domains</Trans></dt>
            <dd>{status.acme.domains.join(", ")}</dd>
            <dt><Trans context="certificate authority">From</Trans></dt>
            <dd>{status.acme.directoryUrl}</dd>
            {status.acme.lastIssuedMs != null && (
              <>
                <dt><Trans>Last issued</Trans></dt>
                <dd>{formatDateTime(status.acme.lastIssuedMs)}</dd>
              </>
            )}
            {status.acme.nextAttemptMs != null && (
              <>
                <dt><Trans>Next attempt</Trans></dt>
                <dd>{formatDateTime(status.acme.nextAttemptMs)}</dd>
              </>
            )}
            {status.acme.lastError && (
              <>
                <dt><Trans>Last error</Trans></dt>
                <dd className="error-text">
                  {status.acme.lastError}
                  {status.acme.consecutiveFailures > 1 && ` (${t`${{ count: status.acme.consecutiveFailures }} failures in a row`})`}
                </dd>
              </>
            )}
          </dl>
        </SettingCard>
      )}
    </>
  );
}
