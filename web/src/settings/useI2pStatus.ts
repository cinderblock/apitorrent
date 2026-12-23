import { useEffect, useState } from "react";

import { api } from "../api/client";
import type { I2pStatus } from "../api/generated/I2pStatus";

const POLL_MS = 3000;

/** How I2P is doing, kept up to date while `wanted`. Null until the server has said. */
export function useI2pStatus(wanted: boolean): I2pStatus | null {
  const [status, setStatus] = useState<I2pStatus | null>(null);
  useEffect(() => {
    if (!wanted) return;
    let alive = true;
    const load = () =>
      void api.stats().then(
        (s) => alive && setStatus(s.i2p),
        () => alive && setStatus(null),
      );
    load();
    const timer = setInterval(load, POLL_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [wanted]);
  return wanted ? status : null;
}
