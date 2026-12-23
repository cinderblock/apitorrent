// The setting for unpacking archives, and the words for it and for what came of it. No React
// here.

import { plural, t } from "@lingui/core/macro";

import type { TorrentArchive } from "../api/generated/TorrentArchive";
import type { Unpack } from "../api/generated/Unpack";
import type { UnpackReport } from "../api/generated/UnpackReport";
import { isFullPath } from "./fileSettings";

export const NO_UNPACK: Unpack = { enabled: false, to: "" };

/** What the daemon would refuse in the setting, said plainly. */
export function unpackProblem(u: Unpack): string | null {
  const to = u.to.trim();
  return to === "" || isFullPath(to) ? null : t`The folder to unpack to must be a full path: ${to}`;
}

/** The setting as it is sent. */
export function trimUnpack(u: Unpack): Unpack {
  return { ...u, to: u.to.trim() };
}

/** "Off", "Next to each archive", "To /srv/unpacked". */
export function describeUnpack(u: Unpack): string {
  if (!u.enabled) return t`Off`;
  const to = u.to.trim();
  return to === "" ? t`When finished, next to each archive` : t`When finished, to ${to}`;
}

export function unpackBusy(a: TorrentArchive): boolean {
  return a.state === "waiting" || a.state === "unpacking";
}

/** Whether asking for it would unpack this one. */
export function canUnpack(a: TorrentArchive): boolean {
  return a.canUnpack && (a.state === "notUnpacked" || a.state === "failed");
}

/** One line on what came of a torrent's archives. */
export function unpackSummary(r: UnpackReport): string {
  const name = r.name;
  const [first, ...more] = r.problems;
  if (!first) {
    const files = plural({ files: r.files }, { one: "# file", other: "# files" });
    return plural({ archives: r.unpacked }, { one: `Unpacked # archive in "${name}": ${files}.`, other: `Unpacked # archives in "${name}": ${files}.` });
  }
  const { archive, why } = first;
  const said = t`Couldn't unpack ${archive} in "${name}": ${why}.`;
  return more.length === 0 ? said : `${said} ${plural({ more: more.length }, { one: "# more archive couldn't be unpacked.", other: "# more archives couldn't be unpacked." })}`;
}
