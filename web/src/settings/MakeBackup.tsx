// The choices for a backup made by hand: with a passphrase, without secrets, and with more.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState } from "react";

import type { MakeBackupRequest } from "../api/generated/MakeBackupRequest";
import { MIN_PASSPHRASE, passphraseProblem } from "./backupSettings";
import { PassphraseInput } from "./PassphraseInput";

export function MakeBackup({
  encrypt: encryptAtFirst,
  passphraseSet,
  includeTrash: trashAtFirst,
  includeSignInLog: signInLogAtFirst,
  busy,
  onMake,
  onCancel,
}: {
  encrypt: boolean;
  /** As automatic backups have them. */
  includeTrash: boolean;
  includeSignInLog: boolean;
  /** The server has a passphrase saved, which is used when none is typed. */
  passphraseSet: boolean;
  busy: boolean;
  onMake: (req: MakeBackupRequest) => void;
  onCancel: () => void;
}) {
  const [encrypt, setEncrypt] = useState(encryptAtFirst);
  const [passphrase, setPassphrase] = useState("");
  const [withoutSecrets, setWithoutSecrets] = useState(false);
  const [includeTrash, setIncludeTrash] = useState(trashAtFirst);
  const [includeSignInLog, setIncludeSignInLog] = useState(signInLogAtFirst);
  const problem = passphrase === "" ? null : passphraseProblem(passphrase);
  const missing = passphrase === "" && !passphraseSet;
  return (
    <form
      className="s-status s-restore"
      onSubmit={(e) => {
        e.preventDefault();
        onMake({ encrypt, passphrase: encrypt && passphrase !== "" ? passphrase : undefined, withoutSecrets, includeTrash, includeSignInLog: includeSignInLog && !withoutSecrets });
      }}
    >
      <label className="check">
        <input type="checkbox" checked={encrypt} onChange={(e) => setEncrypt(e.target.checked)} />
        <span>
          <Trans>Encrypt with a passphrase</Trans>{" "}
          <span className="muted">
            <Trans>Restoring needs the passphrase. If you lose it, nobody can open the backup, so keep a copy somewhere other than this server.</Trans>
          </span>
        </span>
      </label>
      {encrypt && (
        <div className="s-restore-part">
          <label htmlFor="s-make-passphrase">
            <Trans>Passphrase</Trans>
          </label>
          <PassphraseInput id="s-make-passphrase" value={passphrase} placeholder={passphraseSet ? t`Leave blank to use the saved passphrase` : t`At least ${MIN_PASSPHRASE} characters`} onChange={setPassphrase} />
          {problem && <span className="warn-text">{problem}</span>}
        </div>
      )}
      <label className="check">
        <input type="checkbox" checked={withoutSecrets} onChange={(e) => setWithoutSecrets(e.target.checked)} />
        <span>
          <Trans>Leave out passwords and tracker passkeys</Trans>{" "}
          <span className="muted">
            <Trans>
              This also leaves out users, sessions, API tokens, the sign-in log, plugin settings and data, and the certificates and private keys of SSL torrents. Torrents from private
              trackers come back paused until you enter their tracker passkeys again.
            </Trans>
          </span>
        </span>
      </label>
      <label className="check">
        <input type="checkbox" checked={includeTrash} onChange={(e) => setIncludeTrash(e.target.checked)} />
        <span>
          <Trans>Include the list of what&apos;s in the trash</Trans>{" "}
          <span className="muted">
            <Trans>Only the list, not the files.</Trans>
          </span>
        </span>
      </label>
      <label className="check">
        <input type="checkbox" checked={includeSignInLog && !withoutSecrets} disabled={withoutSecrets} onChange={(e) => setIncludeSignInLog(e.target.checked)} />
        <span>
          <Trans>Include the sign-in log</Trans>{" "}
          <span className="muted">
            <Trans>Who signed in, when, and from which IP address.</Trans>
          </span>
        </span>
      </label>
      <div className="s-inline">
        <button type="submit" className="primary" disabled={busy || (encrypt && (missing || problem !== null))}>
          <Trans>Back up</Trans>
        </button>
        <button type="button" onClick={onCancel}>
          <Trans>Cancel</Trans>
        </button>
      </div>
    </form>
  );
}
