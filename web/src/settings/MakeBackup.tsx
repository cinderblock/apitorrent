// The choices for a backup made by hand: with a passphrase, and without secrets.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState } from "react";

import type { MakeBackupRequest } from "../api/generated/MakeBackupRequest";
import { MIN_PASSPHRASE, passphraseProblem } from "./backupSettings";
import { PassphraseInput } from "./PassphraseInput";

export function MakeBackup({
  encrypt: encryptAtFirst,
  passphraseSet,
  busy,
  onMake,
  onCancel,
}: {
  encrypt: boolean;
  /** The server has a passphrase saved, which is used when none is typed. */
  passphraseSet: boolean;
  busy: boolean;
  onMake: (req: MakeBackupRequest) => void;
  onCancel: () => void;
}) {
  const [encrypt, setEncrypt] = useState(encryptAtFirst);
  const [passphrase, setPassphrase] = useState("");
  const [withoutSecrets, setWithoutSecrets] = useState(false);
  const problem = passphrase === "" ? null : passphraseProblem(passphrase);
  const missing = passphrase === "" && !passphraseSet;
  return (
    <form
      className="s-status s-restore"
      onSubmit={(e) => {
        e.preventDefault();
        onMake({ encrypt, passphrase: encrypt && passphrase !== "" ? passphrase : undefined, withoutSecrets });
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
              Users, plugin settings, and SSL torrents&apos; certificates and private keys are left out too. Torrents from private trackers come back paused and need their tracker
              passkeys again before you resume them.
            </Trans>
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
