import { t } from "@lingui/core/macro";

import { SecretRow } from "./SecretRow";

type Password = { password?: string; passwordSet: boolean };

/** A proxy's password. */
export function ProxyPassword({ id, value: p, onChange }: { id: string; value: Password; onChange: (patch: Pick<Password, "password">) => void }) {
  return <SecretRow id={id} label={t`Password`} value={p.password} stored={p.passwordSet} onChange={(password) => onChange({ password })} />;
}
