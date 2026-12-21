// Alternative speeds: the schedule's days and times in words, and what's in force. No React here.

import { t } from "@lingui/core/macro";

import type { AltSpeeds } from "../api/generated/AltSpeeds";
import type { AltSpeedsStatus } from "../api/generated/AltSpeedsStatus";
import type { SpeedPeriod } from "../api/generated/SpeedPeriod";
import type { Weekday } from "../api/generated/Weekday";
import { formatLocale } from "../i18n/format";

export const DAYS: readonly { day: Weekday; short: string; name: string }[] = [
  { day: "monday", short: t`Mon`, name: t`Monday` },
  { day: "tuesday", short: t`Tue`, name: t`Tuesday` },
  { day: "wednesday", short: t`Wed`, name: t`Wednesday` },
  { day: "thursday", short: t`Thu`, name: t`Thursday` },
  { day: "friday", short: t`Fri`, name: t`Friday` },
  { day: "saturday", short: t`Sat`, name: t`Saturday` },
  { day: "sunday", short: t`Sun`, name: t`Sunday` },
];

/** What "Add a time range" starts with: office hours. */
export const NEW_PERIOD: SpeedPeriod = { days: ["monday", "tuesday", "wednesday", "thursday", "friday"], start: 9 * 60, end: 17 * 60 };

const DAY_MINUTES = 24 * 60;

/** Minutes after midnight as a time of day, the way the UI's language writes it. */
export function formatMinutes(minutes: number): string {
  return new Date(minutes * 60_000).toLocaleTimeString(formatLocale(), { timeStyle: "short", timeZone: "UTC" });
}

/** A typed time of day ("9", "9:30 pm", "21:30") as minutes after midnight, or null. */
export function parseMinutes(text: string): number | null {
  // Some locales put a narrow no-break space before AM and PM.
  const m = /^(\d{1,2})(?:[:.](\d{2}))?\s*(?:([ap])\.?\s?m?\.?)?$/iu.exec(text.trim());
  if (!m) return null;
  let hours = Number(m[1]);
  const minutes = Number(m[2] ?? 0);
  if (minutes > 59) return null;
  if (m[3]) {
    if (hours < 1 || hours > 12) return null;
    hours = (hours % 12) + (m[3].toLowerCase() === "p" ? 12 : 0);
  }
  return hours > 23 ? null : hours * 60 + minutes;
}

/** `days` with one added or taken out, in the week's order. */
export function toggleDay(days: readonly Weekday[], day: Weekday): Weekday[] {
  const on = new Set(days);
  if (!on.delete(day)) on.add(day);
  return DAYS.map((d) => d.day).filter((d) => on.has(d));
}

/** What's worth saying about a period's times: that it ends the next day. */
export function periodNote(p: SpeedPeriod): string | null {
  if (p.end === p.start) return p.start === 0 ? t`All day` : t`24 hours, ending the next day`;
  return p.end < p.start ? t`Ends the next day` : null;
}

/** What the daemon would refuse (`speeds::validate`). */
export function altSpeedsProblem(alt: AltSpeeds): string | null {
  return alt.schedule.periods.some((p) => p.days.length === 0) ? t`Each time range in the speed schedule needs at least one day.` : null;
}

/** An offset from UTC: "UTC", "UTC−8", "UTC+5:30". */
export function offsetText(minutes: number): string {
  if (minutes === 0) return "UTC";
  const abs = Math.abs(minutes);
  const rest = abs % 60;
  return `UTC${minutes < 0 ? "−" : "+"}${Math.floor(abs / 60)}${rest ? `:${String(rest).padStart(2, "0")}` : ""}`;
}

/** Whose clock the schedule follows, and what it reads now. */
export function zoneText(s: AltSpeedsStatus, now: number): string {
  const offset = offsetText(s.utcOffsetMinutes);
  const zone = s.timeZone === offset ? s.timeZone : `${s.timeZone}, ${offset}`;
  const minutes = Math.floor(now / 60_000) + s.utcOffsetMinutes;
  const there = ((minutes % DAY_MINUTES) + DAY_MINUTES) % DAY_MINUTES;
  return t`Schedule times use the server's time zone (${zone}), where it's ${{ there: formatMinutes(there) }} now.`;
}

/** Whether they're on, and until when. */
export function altSpeedsText(s: AltSpeedsStatus, when: (ms: number) => string): string {
  if (s.nextChangeAt === null) return s.on ? t`On` : t`Off`;
  const until = when(s.nextChangeAt);
  return s.on ? t`On until ${until}` : t`Off until ${until}`;
}

/** A moment soon to come: the time alone when it's today, else with the day. `zone` names the viewer's time zone. */
export function soon(ms: number, now: number, zone = false): string {
  const at = new Date(ms);
  const time = { hour: "numeric", minute: "2-digit", timeZoneName: zone ? "short" : undefined } as const;
  return at.toDateString() === new Date(now).toDateString()
    ? at.toLocaleTimeString(formatLocale(), time)
    : at.toLocaleString(formatLocale(), { weekday: "short", ...time });
}
