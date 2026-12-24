// Credentials for a server that files are downloaded from: a user name and password, a token, a
// header, or cookies. The server keeps them and never gives them back.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import type { LoginKind } from "../api/generated/LoginKind";
import type { ServerLogin } from "../api/generated/ServerLogin";
import "./detailUx.css";

export interface ServerLoginDraft {
  kind: LoginKind;
  username: string;
  /** The header's name. */
  name: string;
  /** The password, token, header value, or cookies. */
  secret: string;
}

// oxlint-disable-next-line lingui/no-unlocalized-strings -- a header's name
const EXAMPLE_HEADER = "X-Api-Key";

export const NO_SERVER_LOGIN: ServerLoginDraft = { kind: "basic", username: "", name: "", secret: "" };

export const LOGIN_KINDS: ReadonlyArray<{ kind: LoginKind; label: string }> = [
  { kind: "basic", label: t`Username and password` },
  { kind: "bearer", label: t`Bearer token` },
  { kind: "header", label: t`Custom header` },
  { kind: "cookies", label: t`Cookies` },
];

/** What was typed, or `null` while something is missing. */
export function serverLoginOf(d: ServerLoginDraft): ServerLogin | null {
  const secret = d.secret.trim();
  switch (d.kind) {
    case "basic":
      // Some servers take a key as the user name, without a password.
      return d.username.trim() === "" ? null : { kind: "basic", username: d.username.trim(), password: d.secret };
    case "bearer":
      return secret === "" ? null : { kind: "bearer", token: secret };
    case "header":
      return secret === "" || d.name.trim() === "" ? null : { kind: "header", name: d.name.trim(), value: secret };
    case "cookies":
      return secret === "" ? null : { kind: "cookies", value: secret };
  }
}

export function ServerLoginFields({ draft, onChange, disabled = false }: { draft: ServerLoginDraft; onChange: (d: ServerLoginDraft) => void; disabled?: boolean }) {
  const secretLabel = { basic: t`Password`, bearer: t`Token`, header: t`Value`, cookies: t`Cookies` }[draft.kind];
  return (
    <div className="server-login">
      <div className="segmented" role="radiogroup" aria-label={t`How to sign in`}>
        {LOGIN_KINDS.map(({ kind, label }) => (
          <button
            key={kind}
            type="button"
            role="radio"
            aria-checked={draft.kind === kind}
            className={draft.kind === kind ? "active" : ""}
            disabled={disabled}
            onClick={() => onChange({ ...draft, kind })}
          >
            {label}
          </button>
        ))}
      </div>
      <div className="field-row">
        {draft.kind === "basic" && (
          <label className="field grow">
            <span><Trans>Username</Trans></span>
            <input value={draft.username} disabled={disabled} autoComplete="off" autoCapitalize="off" spellCheck={false} onChange={(e) => onChange({ ...draft, username: e.target.value })} />
          </label>
        )}
        {draft.kind === "header" && (
          <label className="field grow">
            <span><Trans>Header name</Trans></span>
            <input value={draft.name} disabled={disabled} placeholder={EXAMPLE_HEADER} autoComplete="off" autoCapitalize="off" spellCheck={false} onChange={(e) => onChange({ ...draft, name: e.target.value })} />
          </label>
        )}
        <label className="field grow">
          <span>{secretLabel}</span>
          <input type="password" value={draft.secret} disabled={disabled} autoComplete="off" onChange={(e) => onChange({ ...draft, secret: e.target.value })} />
        </label>
      </div>
      {draft.kind === "cookies" && (
        <p className="hint"><Trans>The Cookie header value your browser sends when signed in to this server.</Trans></p>
      )}
    </div>
  );
}
