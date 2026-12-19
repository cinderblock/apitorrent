import { i18n } from "@lingui/core";
import { msg } from "@lingui/core/macro";
import { I18nProvider } from "@lingui/react";
import { afterEach, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import { ApiRequestError } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";
import { describeError } from "./flow";
import { LoginPage } from "./LoginPage";

const status: AuthStatus = {
  setupRequired: false,
  authDisabled: false,
  user: null,
  session: null,
  secondFactorRequired: false,
  passkeysAvailable: false,
  passkeyHint: null,
  passwordMode: "fallback",
  insecureTransport: false,
};

function render(s: AuthStatus): string {
  return renderToStaticMarkup(
    <I18nProvider i18n={i18n}>
      <LoginPage status={s} onSignedIn={() => {}} />
    </I18nProvider>,
  );
}

afterEach(() => i18n.loadAndActivate({ locale: "en", messages: {} }));

test("reads as written in English", () => {
  const html = render(status);
  expect(html).toContain("<h1>Sign in</h1>");
  expect(html).toContain("<span>Username</span>");
  expect(html).toContain("Sign in with password</button>");
});

test("shows the active language's messages", () => {
  i18n.loadAndActivate({ locale: "de", messages: { [msg`Password`.id]: "Passwort" } });
  expect(render({ ...status, secondFactorRequired: true })).toContain("<span>Passwort</span>");
});

test("a rate limit says how long to wait", () => {
  expect(describeError(new ApiRequestError(429, "rate_limited", "raw", 1))).toContain("in 1 second.");
  expect(describeError(new ApiRequestError(429, "rate_limited", "raw", 30))).toContain("in 30 seconds.");
  expect(describeError(new ApiRequestError(429, "rate_limited", "raw"))).toBe("raw");
});
