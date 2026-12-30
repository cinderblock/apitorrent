// A new API token, or an old one's new secret: shown once. One for shared media can go straight into
// the config file of the computer it is for.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState } from "react";

import type { CreatedToken } from "../api/generated/CreatedToken";
import { ConnectAssistant } from "../settings/McpCard";
import { TvBoxDialog } from "../settings/TvBoxDialog";

export function ShowToken({ created, rolled = false, onClose }: { created: CreatedToken; rolled?: boolean; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [copied, setCopied] = useState(false);
  const [config, setConfig] = useState(false);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const { name, purpose, space } = created.info;
  return (
    <>
      <dialog ref={dialog} className="dialog" onClose={onClose} aria-labelledby="token-title">
        <h2 id="token-title">{rolled ? <Trans>New secret for “{ph({ name })}”</Trans> : <Trans>Token “{ph({ name })}” created</Trans>}</h2>
        <p>
          {rolled && (
            <>
              <Trans>The old secret no longer works.</Trans>{" "}
            </>
          )}
          <Trans>Copy it now. It won't be shown again.</Trans>
        </p>
        <p className="token-box">
          <code>{created.token}</code>
        </p>
        {purpose === "assistant" && <ConnectAssistant />}
        {purpose === "media" && (
          <p className="muted">
            <Trans>
              Paste it into another apitorrent server (Settings → Media → Media from other servers) or an existing apitorrent-dlnad config file. Are you setting up apitorrent-dlnad for the first time? Download a config file with this token.
            </Trans>
          </p>
        )}
        <div className="actions">
          <button
            type="button"
            onClick={() => {
              void navigator.clipboard?.writeText(created.token).then(() => setCopied(true));
            }}
          >
            {copied ? t`Copied` : t`Copy`}
          </button>
          {purpose === "media" && (
            <button type="button" onClick={() => setConfig(true)}>
              <Trans>Download config with this token…</Trans>
            </button>
          )}
          <button type="button" className="primary" onClick={onClose}>
            <Trans>Done</Trans>
          </button>
        </div>
      </dialog>
      {config && <TvBoxDialog token={created.token} space={space} onClose={() => setConfig(false)} />}
    </>
  );
}
