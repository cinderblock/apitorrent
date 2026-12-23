// Settings → Network → AI assistants: the server's Model Context Protocol endpoint. Its tokens
// are made on the Account page, which says where to connect too (`ConnectAssistant`).

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { api } from "../api/client";
import { isDesktop } from "../desktop/bridge";
import { serverBase } from "../spaces/prefix";
import { Note, SettingCard, ToggleRow } from "./controls";
import type { DraftProps } from "./ServerSections";

const HELP = "https://github.com/cinderblock/apitorrent/blob/master/docs/mcp.md";

/** Where assistants connect. The desktop app's own address isn't the server's: null. */
export function mcpAddress(): string | null {
  return isDesktop() || typeof location === "undefined" ? null : `${location.origin}${serverBase()}/mcp`;
}

function Help() {
  return (
    <a href={HELP} target="_blank" rel="noreferrer noopener">
      <Trans>How to connect Claude, VS Code, and other assistants</Trans>
    </a>
  );
}

export function McpCard({ draft, update }: Pick<DraftProps, "draft" | "update">) {
  const address = mcpAddress();
  return (
    <SettingCard
      title={t`AI assistants`}
      description={t`An AI assistant can look at your torrents, add new ones, and control them. It signs in with an API token and never gets more rights than the person who made the token.`}
    >
      <ToggleRow
        label={t`Let assistants connect`}
        description={t`Uses the Model Context Protocol (MCP)`}
        checked={draft.mcp.enabled}
        onChange={(enabled) => update({ mcp: { enabled } })}
      />
      {draft.mcp.enabled && (
        <Note>
          {address ? (
            <Trans>
              The address is <code>{ph({ address })}</code>. Each person makes an AI assistant token on their Account page, under API tokens.
            </Trans>
          ) : (
            <Trans>
              Use your server&apos;s address with <code>/mcp</code> at the end. Each person makes an AI assistant token on their Account page, under API tokens.
            </Trans>
          )}{" "}
          <Help />
        </Note>
      )}
    </SettingCard>
  );
}

/** With an assistant's new token: where to use it, and whether it would work now. */
export function ConnectAssistant() {
  const [off, setOff] = useState(false);
  useEffect(() => {
    api.settings().then(
      (s) => setOff(!s.mcp.enabled),
      () => {},
    );
  }, []);
  const address = mcpAddress();
  return (
    <>
      {address && (
        <p>
          <Trans>
            Your assistant connects to <code>{ph({ address })}</code> with this token.
          </Trans>{" "}
          <Help />
        </p>
      )}
      {off && (
        <p className="error-text">
          <Trans>Assistants can&apos;t connect yet. A server admin can turn this on in Settings, under Network.</Trans>
        </p>
      )}
    </>
  );
}
