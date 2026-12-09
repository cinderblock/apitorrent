import { THEME_PREFERENCES, type ThemePreference, setTheme, useTheme } from "../theme";
import { IconMoon, IconSun, IconSystem } from "./Icons";

const LABELS: Record<ThemePreference, string> = {
  system: "◐ System",
  light: "☀ Light",
  dark: "☾ Dark",
};

const NAMES: Record<ThemePreference, string> = {
  system: "System theme",
  light: "Light theme",
  dark: "Dark theme",
};

/** This device's colour theme. */
export function ThemePicker() {
  const theme = useTheme();
  return (
    <select
      className="theme-picker"
      aria-label="Colour theme"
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
  return (
    <button
      type="button"
      className="icon-btn"
      aria-label={`${NAMES[theme]} (click for ${NAMES[next].toLowerCase()})`}
      title={`${NAMES[theme]} — click for ${NAMES[next].toLowerCase()}`}
      onClick={() => setTheme(next)}
    >
      {theme === "light" ? <IconSun /> : theme === "dark" ? <IconMoon /> : <IconSystem />}
    </button>
  );
}
