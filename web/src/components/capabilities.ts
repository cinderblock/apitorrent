// What the server says it can do. The desktop app may be connected to an older one.

import { useEffect, useState } from "react";

import { api } from "../api/client";
import { desktop, isDesktop } from "../desktop/bridge";

let known: Promise<ReadonlySet<string>> | null = null;

function load(): Promise<ReadonlySet<string>> {
  known ??= api.info().then(
    (i) => new Set(i.capabilities),
    () => {
      // Ask again next time.
      known = null;
      return new Set<string>();
    },
  );
  return known;
}

/** Whether the server has a feature; false until it has answered. */
export function useCapability(name: string): boolean {
  const [has, setHas] = useState(false);
  useEffect(() => {
    let live = true;
    void load().then((all) => live && setHas(all.has(name)));
    return () => {
      live = false;
    };
  }, [name]);
  return has;
}

/**
 * Whether links to files can be made: a server that people sign in to has them. The desktop
 * app's own server, which only the app reaches, does not.
 */
export function useFileLinks(): boolean {
  const has = useCapability("file-links");
  const [reachable, setReachable] = useState(!isDesktop());
  useEffect(() => {
    if (!isDesktop()) return;
    let live = true;
    void desktop.state().then(
      (s) => live && setReachable(s.connection?.local === false),
      () => live && setReachable(false),
    );
    return () => {
      live = false;
    };
  }, []);
  return has && reachable;
}
