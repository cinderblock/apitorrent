import { t as tr } from "@lingui/core/macro";

import { THEME_PREFERENCES, type ThemePreference, setTheme, useTheme } from "../theme";
import { IconMoon, IconSun, IconSystem } from "./Icons";
import { Tooltip } from "./Tooltip";

const LABELS: Record<ThemePreference, string> = {
  system: tr`◐ System`,
  light: tr`☀ Light`,
  dark: tr`☾ Dark`,
};

const NAMES: Record<ThemePreference, string> = {
  system: tr`System theme`,
  light: tr`Light theme`,
  dark: tr`Dark theme`,
};

/** This device's colour theme. */
export function ThemePicker() {
  const theme = useTheme();
  return (
    <select
      className="theme-picker"
      aria-label={tr`Colour theme`}
      value={theme}
      onChange={(e) => setTheme(e.target.value as ThemePreference)}
    >
      {THEME_PREFERENCES.map((t) => (
        <option key={t} value={t}>
          {LABELS[t]}
        </option>
      ))}
    </select>
  );
}

/** Compact icon button that cycles system → light → dark without taking select width. */
export function ThemeButton() {
  const theme = useTheme();
  const next = THEME_PREFERENCES[(THEME_PREFERENCES.indexOf(theme) + 1) % THEME_PREFERENCES.length]!;
  const label = tr`${{ theme: NAMES[theme] }}. Click for: ${{ next: NAMES[next] }}`;
  const detail = tr`Click for: ${{ next: NAMES[next] }}`;
  return (
    <Tooltip label={NAMES[theme]} detail={detail}>
      <button
        type="button"
        className="icon-btn"
        aria-label={label}
        onClick={() => setTheme(next)}
      >
        {theme === "light" ? <IconSun /> : theme === "dark" ? <IconMoon /> : <IconSystem />}
      </button>
    </Tooltip>
  );
}
