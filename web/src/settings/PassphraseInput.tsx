import { Trans } from "@lingui/react/macro";
import { useState } from "react";

/** A passphrase. A new one shows as it is typed: a typo that nobody saw would lock the backup for good. */
export function PassphraseInput({
  id,
  value,
  onChange,
  placeholder,
  existing = false,
  disabled,
}: {
  id: string;
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  /** It opens something, instead of being chosen now. */
  existing?: boolean;
  disabled?: boolean;
}) {
  const [shown, setShown] = useState(!existing);
  return (
    <span className="s-inline">
      <input
        id={id}
        className="s-text"
        type={shown ? "text" : "password"}
        autoComplete={existing ? "off" : "new-password"}
        autoCapitalize="none"
        spellCheck={false}
        value={value}
        placeholder={placeholder}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value)}
      />
      <button type="button" aria-controls={id} disabled={disabled} onClick={() => setShown(!shown)}>
        {shown ? <Trans context="hide a password">Hide</Trans> : <Trans context="show a password">Show</Trans>}
      </button>
    </span>
  );
}
