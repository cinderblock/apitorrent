// The login of another client's web interface, asked for only where apitorrent can't stop torrents
// there without it. It goes with one request, and lives no longer than the form.

import type { ClientKind } from "../api/generated/ClientKind";
import type { ClientLogin } from "../api/generated/ClientLogin";
import type { ClientReach } from "../api/generated/ClientReach";
import { clientInfo } from "./clients";

export interface LoginDraft {
  url: string;
  username: string;
  password: string;
}

export const NO_LOGIN: LoginDraft = { url: "", username: "", password: "" };

/** What was typed, or `null` for nothing. */
export function loginOf(d: LoginDraft): ClientLogin | null {
  const url = d.url.trim();
  if (url === "" && d.username === "" && d.password === "") return null;
  return { url: url === "" ? null : url, username: d.username, password: d.password };
}

/** Whether something stands in the way of stopping torrents there. */
export function isBlocked(reach: ClientReach): boolean {
  return reach.state === "needsLogin" || reach.state === "unreachable";
}

/** Why torrents can't be stopped in the client yet, with its login to fill in. Nothing when they can. */
export function ClientLoginFields({
  client,
  reach,
  draft,
  setDraft,
}: {
  client: ClientKind;
  reach: ClientReach;
  draft: LoginDraft;
  setDraft: (d: LoginDraft) => void;
}) {
  const { name, web } = clientInfo(client);
  if (!isBlocked(reach)) return null;
  // It starts each field's label.
  const label = web && web.name.charAt(0).toUpperCase() + web.name.slice(1);
  const why =
    reach.state === "unreachable" ? `${reach.message}.` : `apitorrent stops torrents in ${name} through its ${web?.name ?? "remote control"}, which asks for a login.`;
  return (
    <div className="client-login">
      <p className="hint">{why}</p>
      {web && (
        <>
          <div className="field-row">
            <label className="field grow">
              <span>{label} username</span>
              <input value={draft.username} autoComplete="off" spellCheck={false} onChange={(e) => setDraft({ ...draft, username: e.target.value })} />
            </label>
            <label className="field grow">
              <span>{label} password</span>
              <input type="password" value={draft.password} autoComplete="off" onChange={(e) => setDraft({ ...draft, password: e.target.value })} />
            </label>
          </div>
          <label className="field">
            <span>{label} address (optional; empty for the one in its settings)</span>
            <input value={draft.url} placeholder={web.address} spellCheck={false} onChange={(e) => setDraft({ ...draft, url: e.target.value })} />
          </label>
          <p className="hint muted">Used once, to stop them. apitorrent doesn&apos;t save it.</p>
        </>
      )}
    </div>
  );
}
