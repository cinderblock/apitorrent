import { i18n } from "@lingui/core";
import { I18nProvider } from "@lingui/react";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { AuthGate } from "./auth/AuthGate";
import { DesktopGate } from "./desktop/DesktopGate";
import { installDesktop } from "./desktop/install";
import { startI18n } from "./i18n/start";
import "./styles.css";

const desktop = installDesktop();

void startI18n().then(() => {
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <I18nProvider i18n={i18n}>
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
});
