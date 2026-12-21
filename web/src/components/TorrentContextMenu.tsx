import { t } from "@lingui/core/macro";
import { useMemo } from "react";

import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { usePathAvailable } from "../desktop/PathActions";
import { useCapability } from "./capabilities";
import { ContextMenu } from "./ContextMenu";
import type { Point } from "./contextMenuModel";
import { buildTorrentMenuEntries, buildTorrentMenuHeader, type TorrentMenuActions } from "./torrentMenuModel";
import { useStorageRoots } from "./WebLink";
import { webUrl } from "./webLinks";

type WrapperActions = Omit<TorrentMenuActions, "canOpenLocal" | "webBrowseUrl" | "sendsFiles">;

interface Props {
  anchor: Point;
  torrents: TorrentSummary[];
  actions: WrapperActions;
  onClose: () => void;
}

/**
 * Context menu for one or more torrents. Resolves desktop path availability and web
 * storage-root links for single-torrent selections automatically.
 */
export function TorrentContextMenu({ anchor, torrents, actions, onClose }: Props) {
  const single = torrents.length === 1 ? torrents[0]! : null;
  const pathAvailable = usePathAvailable(single?.savePath ?? null);
  const roots = useStorageRoots();
  const sendsFiles = useCapability("file-content");
  const webBrowseUrl = useMemo(
    () => (single ? webUrl(roots, single.savePath, "", true) : null),
    [roots, single],
  );
  const header = useMemo(() => buildTorrentMenuHeader(torrents), [torrents]);
  const entries = useMemo(
    () =>
      buildTorrentMenuEntries(torrents, {
        ...actions,
        canOpenLocal: single !== null && pathAvailable === null,
        webBrowseUrl,
        sendsFiles,
      }),
    [torrents, actions, single, pathAvailable, webBrowseUrl, sendsFiles],
  );

  return (
    <ContextMenu
      anchor={anchor}
      ariaLabel={single ? t`Actions for ${{ name: single.name }}` : t`Actions for ${{ count: torrents.length }} torrents`}
      header={header}
      entries={entries}
      onClose={onClose}
    />
  );
}
