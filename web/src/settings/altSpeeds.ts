// Alternative speeds: the schedule's days and times in words, and what's in force. No React here.

import type { AltSpeeds } from "../api/generated/AltSpeeds";
import type { AltSpeedsStatus } from "../api/generated/AltSpeedsStatus";
import type { SpeedPeriod } from "../api/generated/SpeedPeriod";
import type { Weekday } from "../api/generated/Weekday";

export const DAYS: readonly { day: Weekday; short: string; name: string }[] = [
  { day: "monday", short: "Mon", name: "Monday" },
  { day: "tuesday", short: "Tue", name: "Tuesday" },
  { day: "wednesday", short: "Wed", name: "Wednesday" },
  { day: "thursday", short: "Thu", name: "Thursday" },
  { day: "friday", short: "Fri", name: "Friday" },
  { day: "saturday", short: "Sat", name: "Saturday" },
  { day: "sunday", short: "Sun", name: "Sunday" },
];

/** What "Add a time" starts with: office hours. */
export const NEW_PERIOD: SpeedPeriod = { days: ["monday", "tuesday", "wednesday", "thursday", "friday"], start: 9 * 60, end: 17 * 60 };

const DAY_MINUTES = 24 * 60;

/** Minutes after midnight as a time of day, the way the user's locale writes it. */
export function formatMinutes(minutes: number): string {
  return new Date(minutes * 60_000).toLocaleTimeString(undefined, { timeStyle: "short", timeZone: "UTC" });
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
  if (p.end === p.start) return "A full 24 hours";
  return p.end < p.start ? "Ends the next day" : null;
}

/** What the daemon would refuse (`speeds::validate`). */
export function altSpeedsProblem(alt: AltSpeeds): string | null {
  return alt.schedule.periods.some((p) => p.days.length === 0) ? "Each time in the speed schedule needs a day." : null;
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
  return `Times are in the server's time zone (${zone}), where it's ${formatMinutes(there)} now.`;
}

/** Whether they're on, and until when. */
export function altSpeedsText(s: AltSpeedsStatus, when: (ms: number) => string): string {
  const state = s.on ? "On" : "Off";
  if (s.nextChangeAt !== null) return `${state} until ${when(s.nextChangeAt)}`;
  return state;
}

/** A moment soon to come: the time alone when it's today, else with the day. */
export function soon(ms: number, now: number): string {
  const at = new Date(ms);
  const time = { hour: "numeric", minute: "2-digit" } as const;
  return at.toDateString() === new Date(now).toDateString()
    ? at.toLocaleTimeString(undefined, time)
    : at.toLocaleString(undefined, { weekday: "short", ...time });
}
