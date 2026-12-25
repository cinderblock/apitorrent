import { ph, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useId, useRef, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { SslStatus } from "../api/generated/SslStatus";
import { describeError } from "../auth/flow";
import { describeCertificate, describeCertificateProblem, NO_PEM, takePem, toFiles, type PemParts } from "./certificateModel";
import { IconCheck } from "./Icons";
import "./certificate.css";

/** More than any certificate or key takes. */
const MAX_FILE = 256 * 1024;

/**
 * Takes a certificate and its private key, from files or pasted, in any order. What it recognizes
 * leaves the text box and is ticked off, so a key doesn't stay on the screen.
 */
export function CertificateFields({ value, onChange, disabled = false }: { value: PemParts; onChange: (value: PemParts) => void; disabled?: boolean }) {
  const input = useRef<HTMLInputElement>(null);
  const hintId = useId();
  const [rest, setRest] = useState("");
  const [problem, setProblem] = useState<string | null>(null);

  const choose = async (files: File[]) => {
    const texts = await Promise.all(files.map((f) => (f.size <= MAX_FILE ? f.text() : "")));
    const none = files.find((_, i) => takePem(texts[i] ?? "", NO_PEM).found === 0);
    setProblem(none ? tr`${{ file: none.name }} doesn't contain a certificate or private key in PEM format. Choose another file, or ask the publisher for PEM files.` : null);
    const { parts, found } = takePem(texts.join("\n"), value);
    if (found > 0) onChange(parts);
  };

  return (
    <div className="certificate-fields">
      <p className="hint muted" id={hintId}>
        <Trans>Add the certificate and private key from the publisher. The server never shows the private key again.</Trans>
      </p>
      <input
        ref={input}
        type="file"
        multiple
        hidden
        accept=".pem,.crt,.cer,.key,.txt"
        onChange={(e) => {
          void choose(Array.from(e.target.files ?? []));
          // The same file can be chosen again.
          e.target.value = "";
        }}
      />
      <button type="button" className="certificate-choose" disabled={disabled} onClick={() => input.current?.click()}>
        <Trans>Choose files…</Trans>
      </button>
      <textarea
        rows={3}
        aria-label={tr`Certificate and private key`}
        aria-describedby={hintId}
        placeholder={tr`Or paste the text here`}
        spellCheck={false}
        autoCapitalize="off"
        autoCorrect="off"
        readOnly={disabled}
        value={rest}
        onChange={(e) => {
          const read = takePem(e.target.value, value);
          setProblem(null);
          setRest(read.found > 0 ? read.rest : e.target.value);
          if (read.found > 0) onChange(read.parts);
        }}
      />
      {problem && (
        <p className="error-text" role="alert">
          {said(problem)}
        </p>
      )}
      <ul className="certificate-parts" role="status">
        <Part have={value.certificate !== ""} there={tr`Certificate added`} missing={tr`No certificate yet`} />
        <Part have={value.privateKey !== ""} there={tr`Private key added`} missing={tr`No private key yet`} />
      </ul>
    </div>
  );
}

function Part({ have, there, missing }: { have: boolean; there: string; missing: string }) {
  if (!have) return <li className="muted">{missing}</li>;
  return (
    <li className="is-there">
      <IconCheck size={13} /> {there}
    </li>
  );
}

/** An SSL torrent's certificate in its details: how it does, and a form to change it. */
export function CertificateEditor({ id, ssl, refetch, readOnly }: { id: string; ssl: SslStatus; refetch: () => void; readOnly: boolean }) {
  const [mode, setMode] = useState<"shown" | "edit" | "remove">("shown");
  const [parts, setParts] = useState(NO_PEM);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const close = () => {
    setMode("shown");
    setParts(NO_PEM);
    setError(null);
  };
  const save = async (run: () => Promise<SslStatus>) => {
    setBusy(true);
    setError(null);
    try {
      await run();
      close();
      refetch();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="certificate">
      {ssl.problem && <p className="error-text">{describeCertificateProblem(ssl.problem)}</p>}
      {ssl.certificate && <p className={ssl.problem ? "muted" : undefined}>{describeCertificate(ssl.certificate)}</p>}
      {ssl.certificate && ssl.problem === "otherTorrent" && (
        <p className="muted">
          <Trans>This certificate is for {ph({ names: ssl.certificate.names.join(", ") })}.</Trans>
        </p>
      )}
      {!readOnly && mode === "shown" && (
        <span className="inline-edit">
          <button type="button" className="link" onClick={() => setMode("edit")}>
            {ssl.certificate ? <Trans>Replace certificate</Trans> : <Trans>Add certificate</Trans>}
          </button>
          {ssl.certificate && (
            <button type="button" className="link" onClick={() => setMode("remove")}>
              <Trans>Remove certificate</Trans>
            </button>
          )}
        </span>
      )}
      {mode === "edit" && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void save(() => api.setCertificate(id, toFiles(parts)));
          }}
        >
          <CertificateFields value={parts} onChange={setParts} disabled={busy} />
          <div className="tracker-editor-buttons">
            <button type="submit" className="primary" disabled={busy || parts.certificate === ""}>
              <Trans>Save</Trans>
            </button>
            <button type="button" onClick={close} disabled={busy}>
              <Trans>Cancel</Trans>
            </button>
          </div>
        </form>
      )}
      {mode === "remove" && (
        <>
          <p>
            <Trans>Remove the certificate and its private key? The torrent will stop until you add a new certificate and private key.</Trans>
          </p>
          <div className="tracker-editor-buttons">
            <button type="button" className="danger" disabled={busy} onClick={() => void save(() => api.removeCertificate(id))}>
              <Trans>Remove</Trans>
            </button>
            <button type="button" onClick={close} disabled={busy}>
              <Trans>Cancel</Trans>
            </button>
          </div>
        </>
      )}
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
    </div>
  );
}
