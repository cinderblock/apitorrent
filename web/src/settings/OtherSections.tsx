// Settings sections that act at once instead of through the Save bar: banned peers, the
// imports from other clients, and this device's appearance.

import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { Ban } from "../api/generated/Ban";
import { CopyableValue } from "../components/CopyableValue";
import { FollowedClients } from "../components/FollowedClients";
import { FoundClients } from "../components/FoundClients";
import { OtherMachine } from "../components/OtherMachine";
import { TakeOverSection } from "../components/TakeOverSection";
import { isDesktop } from "../desktop/bridge";
import { formatDateTime } from "../format";
import { chooseLanguage, chosenLanguage, languageChoices } from "../i18n/choices";
import { setDetailsMode, useDetailsMode, type DetailsMode } from "../state/details";
import { setSelectionStyle, useSelectionStyle, type SelectionStyle } from "../state/selectionStyle";
import { THEME_PREFERENCES, setTheme, useTheme, type ThemePreference } from "../theme";
import { ChoiceCards, Empty, SettingCard, type Choice } from "./controls";

/** How to send a better translation. */
const TRANSLATION_HELP = "https://github.com/cinderblock/apitorrent/blob/master/docs/translating.md";

const BAN_REASONS: Record<Ban["reason"], string> = {
  badData: tr`Sent data that failed verification`,
  untrusted: tr`In too many failed pieces`,
  manual: tr`Banned by hand`,
};

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export function BansSection({ mayChange }: { mayChange: boolean }) {
  const [bans, setBans] = useState<Ban[] | null>(null);
  const [ip, setIp] = useState("");
  const [error, setError] = useState<string | null>(null);
  const load = () => {
    api.bans().then(setBans, (e: unknown) => setError(message(e)));
  };
  useEffect(load, []);
  return (
    <SettingCard
      title={tr`Banned peers`}
      description={tr`Peers are banned for a while when they send data that fails the torrent's hashes. Bans and unbans apply at once.`}
      footer={
        mayChange && (
          <form
            className="s-add"
            onSubmit={(e) => {
              e.preventDefault();
              void api.ban(ip.trim()).then(
                () => {
                  setIp("");
                  setError(null);
                  load();
                },
                (err: unknown) => setError(message(err)),
              );
            }}
          >
            <input aria-label={tr`Address to ban`} value={ip} placeholder={tr`IP or I2P address`} spellCheck={false} onChange={(e) => setIp(e.target.value)} />
            <button type="submit" disabled={ip.trim() === ""}>
              <Trans>Ban</Trans>
            </button>
          </form>
        )
      }
    >
      {bans?.length === 0 && <Empty><Trans>Nobody is banned.</Trans></Empty>}
      {bans && bans.length > 0 && (
        <ul className="s-list">
          {bans.map((b) => (
            <li key={b.ip}>
              <div className="s-list-main">
                <CopyableValue value={b.ip} what={tr`address`} />
                <span className="muted">
                  {BAN_REASONS[b.reason]}
                  {b.count > 1 && ` (${plural({ count: b.count }, { one: "# time", other: "# times" })})`} · <Trans>until {ph({ until: formatDateTime(b.until) })}</Trans>
                </span>
              </div>
              {mayChange && (
                <div className="s-list-actions">
                  <button type="button" onClick={() => void api.unban(b.ip).then(load, (e: unknown) => setError(message(e)))}>
                    <Trans>Unban</Trans>
                  </button>
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
      {error && <p className="error-text">{said(error)}</p>}
    </SettingCard>
  );
}

export function ImportSection({ onImport }: { onImport: () => void }) {
  return (
    <>
      <SettingCard
        title={tr`Import from another client`}
        description={tr`A wizard that finds other clients on this server, lists their torrents with filters, and imports the ones you pick into a space, or a new one. Each torrent runs in only one client at a time, so you can take over a few at a time, or all at once.`}
      >
        <FoundClients />
        <div>
          <button type="button" className="primary" onClick={onImport}>
            <Trans>Import from another client…</Trans>
          </button>
        </div>
        <FollowedClients />
      </SettingCard>
      <SettingCard
        title={tr`Move from another machine`}
        description={tr`For a client that runs somewhere else, such as on the server you are leaving. apitorrent copies the files straight from that machine over SSH and checks them. Torrents move one at a time: each keeps running there until it is ready here.`}
      >
        <OtherMachine />
      </SettingCard>
      <TakeOverSection />
    </>
  );
}

const THEMES: readonly Choice<ThemePreference>[] = [
  { value: "system", label: tr`◐ System`, description: tr`Follow this device's setting.` },
  { value: "light", label: tr`☀ Light` },
  { value: "dark", label: tr`☾ Dark` },
];

const DETAILS: readonly Choice<DetailsMode>[] = [
  { value: "panel", label: tr`Panel under the list`, description: tr`Click a torrent to show its details below the list. Double-click still opens a window.` },
  { value: "window", label: tr`Separate windows`, description: tr`Click only selects. Double-click opens the torrent in a window of its own.` },
];

const SELECTION: readonly Choice<SelectionStyle>[] = [
  { value: "boxes", label: tr`☑ Checkboxes`, description: tr`A box on every row. Click a box to add or drop that torrent; the header box selects them all.` },
  { value: "count", label: tr`Highlight only`, description: tr`No boxes. Ctrl-click (⌘ on a Mac) adds a torrent, Shift-click a range, Ctrl+A all.` },
];

export function AppearanceSection() {
  const theme = useTheme();
  const details = useDetailsMode();
  const selection = useSelectionStyle();
  // The desktop app opens a plain link in the default browser.
  const newTab = isDesktop() ? {} : { target: "_blank" };
  return (
    <>
      <SettingCard title={tr`Theme`} description={tr`Only for this browser or app; applies at once.`}>
        <ChoiceCards label={tr`Theme`} columns={3} value={theme} options={THEMES.filter((t) => THEME_PREFERENCES.includes(t.value))} onChange={setTheme} />
      </SettingCard>
      <SettingCard
        title={tr`Language`}
        description={
          <Trans>
            Only for this browser or app; changing the language reloads the page. Translations are machine-made, and{" "}
            <a href={TRANSLATION_HELP} rel="noreferrer" {...newTab}>
              corrections are welcome
            </a>
            .
          </Trans>
        }
      >
        <ChoiceCards label={tr`Language`} columns={3} value={chosenLanguage()} options={languageChoices()} onChange={chooseLanguage} />
      </SettingCard>
      <SettingCard
        title={tr`Torrent details`}
        description={tr`Where a torrent's details show on a wide screen. Torrent windows stay open after the list's window closes. Only for this browser or app.`}
      >
        <ChoiceCards label={tr`Torrent details`} columns={2} value={details} options={DETAILS} onChange={setDetailsMode} />
      </SettingCard>
      <SettingCard
        title={tr`Selecting torrents`}
        description={tr`How the list on a wide screen shows which torrents are selected, for actions and Edit. Phones always show boxes. Only for this browser or app.`}
      >
        <ChoiceCards label={tr`Selecting torrents`} columns={2} value={selection} options={SELECTION} onChange={setSelectionStyle} />
      </SettingCard>
    </>
  );
}
