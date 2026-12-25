// Settings → Files → Folder for other programs: every finished file in one read-only folder, with
// archives as folders. It is saved with the page's Save bar; how it goes is asked for while the
// card is there. Not shown for a server that can't do it (it takes Linux).

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { ReadOnlyFolder } from "../api/generated/ReadOnlyFolder";
import type { ReadOnlyFolderProblem } from "../api/generated/ReadOnlyFolderProblem";
import type { ReadOnlyFolderStatus } from "../api/generated/ReadOnlyFolderStatus";
import { SettingCard, SettingRow, ToggleRow } from "./controls";
import type { DraftProps } from "./ServerSections";

const HELP = "https://github.com/cinderblock/apitorrent#a-folder-for-media-servers";
const POLL_MS = 3000;

export function ReadOnlyFolderCard({ draft, update }: Pick<DraftProps, "draft" | "update">) {
  const [status, setStatus] = useState<ReadOnlyFolderStatus | null>(null);
  useEffect(() => {
    // An older server doesn't have it: no card then either.
    const load = () => void api.readOnlyFolder().then(setStatus, () => {});
    load();
    const timer = setInterval(load, POLL_MS);
    return () => clearInterval(timer);
  }, []);
  if (!status?.supported) return null;
  return <ReadOnlyFolderView value={draft.readOnlyFolder} status={status} onChange={(readOnlyFolder) => update({ readOnlyFolder })} />;
}

function reason(problem: ReadOnlyFolderProblem | null): string {
  switch (problem) {
    case "folder":
      return t`The folder can't be created or opened.`;
    case "notEmpty":
      return t`The folder isn't empty.`;
    case "noFuse":
      return t`FUSE isn't installed on the server.`;
    case "notAllowed":
      return t`apitorrent isn't allowed to mount folders. Systemd services and containers often block this.`;
    case "everyoneNotAllowed":
      return t`/etc/fuse.conf on the server doesn't allow sharing with other users. Add the line user_allow_other to it.`;
    case "other":
    case null:
      return t`The folder couldn't be set up.`;
  }
}

export function ReadOnlyFolderView({ value, status, onChange }: { value: ReadOnlyFolder; status: ReadOnlyFolderStatus; onChange: (v: ReadOnlyFolder) => void }) {
  return (
    <SettingCard
      title={t`Folder for other programs`}
      description={t`Shows the finished files of every space in one read-only folder on the server, for media servers and other programs. Archives appear as folders, so their files can be opened without unpacking a copy.`}
    >
      <ToggleRow label={t`Show finished files in a folder`} checked={value.enabled} onChange={(enabled) => onChange({ ...value, enabled })}>
        <SettingRow label={t`Folder`} description={t`Full path to an empty folder, outside your download folders.`} htmlFor="s-read-only-folder" wide>
          <input
            id="s-read-only-folder"
            className="s-text"
            value={value.path}
            // oxlint-disable-next-line lingui/no-unlocalized-strings -- a path
            placeholder="/srv/media"
            spellCheck={false}
            autoComplete="off"
            onChange={(e) => onChange({ ...value, path: e.target.value })}
          />
        </SettingRow>
        <ToggleRow
          label={t`Let every user on the server read it`}
          description={t`Needed when a media server runs as a different user. Anyone with an account on the server can then read finished files from every space.`}
          checked={value.everyone}
          onChange={(everyone) => onChange({ ...value, everyone })}
        />
      </ToggleRow>
      {status.state !== "off" && (
        <div className="s-status" role="status">
          {status.state === "on" && <p><Trans>The folder is ready.</Trans></p>}
          {status.state === "changing" && <p className="muted"><Trans>Applying…</Trans></p>}
          {status.state === "failed" && (
            <div>
              <p className="error-text">{said(reason(status.problem))}</p>
              {status.error && <p className="muted"><code>{status.error}</code></p>}
              <p className="muted">
                <Trans>
                  apitorrent keeps trying. <a href={HELP} target="_blank" rel="noreferrer">How to set it up</a>
                </Trans>
              </p>
            </div>
          )}
        </div>
      )}
    </SettingCard>
  );
}
