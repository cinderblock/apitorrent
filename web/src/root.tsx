// Renders the app. Loaded by main.tsx once the language is active.

import { i18n } from "@lingui/core";
import { I18nProvider } from "@lingui/react";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { AuthGate } from "./auth/AuthGate";
import { DesktopGate } from "./desktop/DesktopGate";
import { installDesktop } from "./desktop/install";
import { SaidMessage } from "./i18n/said";

const desktop = installDesktop();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <I18nProvider i18n={i18n} defaultComponent={SaidMessage}>
      {desktop ? (
        <DesktopGate>
          <AuthGate />
        </DesktopGate>
      ) : (
        <AuthGate />
      )}
    </I18nProvider>
  </StrictMode>,
);
