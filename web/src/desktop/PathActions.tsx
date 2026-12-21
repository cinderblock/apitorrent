// "Show in folder" and "Open" for a torrent's files, in the desktop app. They work through a
// verified path mapping (Remote) or directly (Local); otherwise they say why not.

import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { desktop, isDesktop, type PathAction } from "./bridge";
import { addNotice } from "./notices";
import { describe } from "./util";

// One availability check per save path for a while, not one per file row.
const AVAILABILITY_TTL_MS = 15_000;
const availability = new Map<string, { at: number; result: Promise<string | null> }>();

function checkAvailable(savePath: string): Promise<string | null> {
  const hit = availability.get(savePath);
  if (hit && Date.now() - hit.at < AVAILABILITY_TTL_MS) return hit.result;
  const result = desktop.pathAvailable(savePath).catch((e: unknown) => describe(e));
  availability.set(savePath, { at: Date.now(), result });
  return result;
}

/** `undefined` while checking, `null` when available, else why not. */
export function usePathAvailable(savePath: string | null): string | null | undefined {
  const [state, setState] = useState<string | null | undefined>(undefined);
  useEffect(() => {
    if (!savePath || !isDesktop()) {
      setState(undefined);
      return;
    }
    let live = true;
    void checkAvailable(savePath).then((r) => live && setState(r));
    return () => {
      live = false;
    };
  }, [savePath]);
  return state;
}

export function runPathAction(action: PathAction, savePath: string, file?: string) {
  desktop.pathAction(action, savePath, file).catch((e: unknown) => {
    // The mapping may have changed since; check again next time.
    availability.delete(savePath);
    addNotice(describe(e));
  });
}

interface Props {
  savePath: string;
  /** A path inside the save directory, joined with `/` (a torrent's folder or file); without it, the directory itself. */
  file?: string;
  /** Show why the buttons aren't there (once per pane, not on every file row). */
  explain?: boolean;
}

export function PathActions({ savePath, file, explain = false }: Props) {
  const available = usePathAvailable(savePath);
  if (!isDesktop() || available === undefined) return null;
  if (available !== null) return explain ? <span className="muted path-unavailable">{available}</span> : null;
  return (
    <span className="path-actions">
      <button type="button" className="link" onClick={() => runPathAction("reveal", savePath, file)}>
        <Trans>Show in folder</Trans>
      </button>
      <button type="button" className="link" onClick={() => runPathAction("open", savePath, file)}>
        <Trans>Open</Trans>
      </button>
    </span>
  );
}
