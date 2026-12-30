import { useCallback, useState, type ReactNode } from "react";

import { authApi } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";
import { Cancelled, withReauth } from "./flow";
import { ReauthDialog } from "./ReauthDialog";

/**
 * For what needs a recent sign-in, on a page that has no `AuthStatus`: `confirmed` runs it, and asks
 * who it is first if the server wants to know. `dialog` belongs somewhere on the page.
 */
export function useReauth(reason: string): { confirmed: <T>(action: () => Promise<T>) => Promise<T>; dialog: ReactNode } {
  const [asking, setAsking] = useState<{ status: AuthStatus; resolve: () => void; reject: (e: unknown) => void } | null>(null);
  const confirmed = useCallback(
    <T,>(action: () => Promise<T>) =>
      withReauth(action, async () => {
        const status = await authApi.status();
        await new Promise<void>((resolve, reject) => setAsking({ status, resolve, reject }));
      }),
    [],
  );
  const dialog = asking && (
    <ReauthDialog
      status={asking.status}
      reason={reason}
      onDone={() => {
        asking.resolve();
        setAsking(null);
      }}
      onCancel={() => {
        asking.reject(new Cancelled());
        setAsking(null);
      }}
    />
  );
  return { confirmed, dialog };
}
