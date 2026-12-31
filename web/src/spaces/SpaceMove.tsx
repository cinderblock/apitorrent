// Where a space's torrents move once they complete: as the server's settings say, nowhere, or
// to a folder of its own.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useRef } from "react";

import type { MoveCompleted } from "../api/generated/MoveCompleted";
import { NO_MOVE } from "../components/fileSettings";
import { MoveCompletedFields } from "../components/MoveCompletedFields";
import { ChoiceCards, type Choice } from "../settings/controls";
import "../settings/settings.css";

type Whose = "server" | "off" | "own";

const NEW_MOVE: MoveCompleted = { enabled: true, to: "", when: "wholeTorrent", rules: [] };

export function SpaceMove({
  value,
  onChange,
}: {
  /** The space's own; null: the server's. */
  value: MoveCompleted | null;
  onChange: (own: MoveCompleted | null) => void;
}) {
  // Its folder and rules before another choice was picked, to come back to.
  const before = useRef<MoveCompleted>(NEW_MOVE);
  const options: Choice<Whose>[] = [
    { value: "server", label: t`Same as the server`, description: t`As set in Settings → Files.` },
    { value: "off", label: t`Leave in place`, description: t`Files stay in their save folder.` },
    { value: "own", label: t`Its own folder`, description: t`Choose where this space's completed files move.` },
  ];
  return (
    <div className="space-networks">
      <ChoiceCards
        label={t`Moving this space's completed files`}
        columns={3}
        value={value === null ? "server" : value.enabled ? "own" : "off"}
        options={options}
        onChange={(whose) => {
          if (value?.enabled) before.current = value;
          onChange(whose === "server" ? null : whose === "off" ? NO_MOVE : before.current);
        }}
      />
      {value?.enabled && (
        <MoveCompletedFields
          idPrefix="space-move"
          value={value}
          onChange={onChange}
          note={t`If the space has storage roots, the folder must be inside one of them.`}
        />
      )}
      <p className="hint muted">
        <Trans>
          Applies to torrents that complete from now on. Finished torrents stay in place, unless you select them in the list, edit them, and choose to move them. A
          group or a torrent can have its own setting.
        </Trans>
      </p>
    </div>
  );
}
