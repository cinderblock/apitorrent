import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import type { ReactNode } from "react";

import { SettingRow } from "./controls";

/** A secret that is write-only. The server says only whether one is stored; leaving the box empty
    keeps it, and Remove clears it. */
export function SecretRow({
  id,
  label,
  hint,
  value,
  stored,
  onChange,
}: {
  id: string;
  label: string;
  /** What it is, before the words that say whether there is one. */
  hint?: ReactNode;
  value: string | undefined;
  stored: boolean;
  onChange: (value: string | undefined) => void;
}) {
  const removing = value === "";
  const state = removing ? t`will be removed` : value !== undefined ? t`will be replaced` : stored ? t`saved` : t`none`;
  return (
    <SettingRow
      label={label}
      description={
        <>
          {hint} {t`Stored, never shown (${state})`}
        </>
      }
      htmlFor={id}
    >
      <span className="s-inline">
        <input
          id={id}
          className="s-text"
          type="password"
          autoComplete="new-password"
          value={removing ? "" : (value ?? "")}
          placeholder={stored && !removing ? t`Leave empty to keep it` : ""}
          onChange={(e) => onChange(e.target.value === "" ? undefined : e.target.value)}
        />
        {stored && !removing && (
          <button type="button" onClick={() => onChange("")}>
            <Trans>Remove</Trans>
          </button>
        )}
        {removing && (
          <button type="button" onClick={() => onChange(undefined)}>
            <Trans>Keep</Trans>
          </button>
        )}
      </span>
    </SettingRow>
  );
}
