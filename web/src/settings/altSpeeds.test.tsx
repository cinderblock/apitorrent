import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import type { AltSpeedsStatus } from "../api/generated/AltSpeedsStatus";
import { AltSpeedsSwitch } from "../components/AltSpeedsSwitch";
import { altSpeedsText, formatMinutes, offsetText, parseMinutes, periodNote, toggleDay, zoneText } from "./altSpeeds";

const STATUS: AltSpeedsStatus = {
  on: false,
  differs: true,
  downloadRate: 0,
  uploadRate: 102400,
  scheduled: true,
  held: false,
  nextChangeAt: 5,
  timeZone: "America/Los_Angeles",
  utcOffsetMinutes: -480,
};

describe("the speed schedule", () => {
  test("times are read the way people write them", () => {
    expect(["9", "9:30 pm", "21:30", "12 am", "12 PM", "9:30\u202fPM", "9.05"].map(parseMinutes)).toEqual([540, 1290, 1290, 0, 720, 1290, 545]);
    expect(["", "24", "13 pm", "0 am", "9:60", "noon", "9:3"].map(parseMinutes)).toEqual([null, null, null, null, null, null, null]);
    // What the field shows reads back as the same time.
    for (const m of [0, 545, 720, 1439]) expect(parseMinutes(formatMinutes(m))).toBe(m);
  });

  test("days keep the week's order", () => {
    expect(toggleDay(["tuesday", "sunday"], "monday")).toEqual(["monday", "tuesday", "sunday"]);
    expect(toggleDay(["tuesday", "sunday"], "tuesday")).toEqual(["sunday"]);
  });

  test("a period past midnight says so", () => {
    const at = (start: number, end: number) => periodNote({ days: ["monday"], start, end });
    expect([at(60, 120), at(120, 60), at(60, 60)]).toEqual([null, "Ends the next day", "A full 24 hours"]);
  });

  test("the server's zone and its time now are named", () => {
    expect([0, -480, 330].map(offsetText)).toEqual(["UTC", "UTC−8", "UTC+5:30"]);
    const now = Date.UTC(2026, 11, 19, 1, 30);
    expect(zoneText(STATUS, now)).toBe(`Times are in the server's time zone (America/Los_Angeles, UTC−8), where it's ${formatMinutes(17 * 60 + 30)} now.`);
    expect(zoneText({ ...STATUS, timeZone: "UTC", utcOffsetMinutes: 0 }, now)).toContain("time zone (UTC), where");
  });

  test("the state says until when", () => {
    const when = (ms: number) => `T${ms}`;
    expect(altSpeedsText(STATUS, when)).toBe("Off until T5");
    expect(altSpeedsText({ ...STATUS, on: true, nextChangeAt: null }, when)).toBe("On");
  });
});

describe("AltSpeedsSwitch", () => {
  const show = (patch: Partial<AltSpeedsStatus>, mayChange: boolean) =>
    renderToStaticMarkup(<AltSpeedsSwitch status={{ ...STATUS, ...patch }} busy={false} onChange={mayChange ? () => {} : undefined} />);

  test("is a switch for those who may change it, and text for others while on", () => {
    expect(show({}, true)).toContain('role="switch"');
    // Only the first letter: the time keeps its "Mon" and "AM".
    expect(show({ nextChangeAt: Date.UTC(2020, 0, 6, 12) }, true)).toMatch(/>off until [A-Z]/);
    expect(show({ on: true }, true)).toContain('aria-checked="true"');
    expect(show({ on: true }, false)).not.toContain('role="switch"');
    expect(show({ on: true }, false)).toContain("Alternative speeds");
    expect(show({}, false)).toBe("");
  });

  test("hides when there's nothing to switch", () => {
    expect(show({ differs: false }, true)).toBe("");
  });
});
