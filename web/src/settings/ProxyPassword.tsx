import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import { SettingRow } from "./controls";

type Password = { password?: string; passwordSet: boolean };

/** A proxy's password: write-only. The server says only whether one is stored; leaving the box
    empty keeps it, and Remove clears it. */
export function ProxyPassword({ id, value: p, onChange }: { id: string; value: Password; onChange: (patch: Pick<Password, "password">) => void }) {
  const removing = p.password === "";
  const state = removing ? t`will be removed` : p.password !== undefined ? t`will be replaced` : p.passwordSet ? t`saved` : t`none`;
  return (
    <SettingRow label={t`Password`} description={t`Stored, never shown (${state})`} htmlFor={id}>
      <span className="s-inline">
        <input
          id={id}
          className="s-text"
          type="password"
          autoComplete="new-password"
          value={removing ? "" : (p.password ?? "")}
          placeholder={p.passwordSet && !removing ? t`Leave empty to keep it` : ""}
          onChange={(e) => onChange({ password: e.target.value === "" ? undefined : e.target.value })}
        />
        {p.passwordSet && !removing && (
          <button type="button" onClick={() => onChange({ password: "" })}>
            <Trans>Remove</Trans>
          </button>
        )}
        {removing && (
          <button type="button" onClick={() => onChange({ password: undefined })}>
            <Trans>Keep</Trans>
          </button>
        )}
      </span>
    </SettingRow>
  );
}
