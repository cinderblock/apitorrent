import { setupI18n } from "@lingui/core";
import { afterEach, expect, test } from "bun:test";

import { clampMenuPosition, submenuPosition } from "../components/contextMenuModel";
import { formatBytes } from "../format";
import { forwardArrow, isolate, isolateTerms, isolateValues, isRtlLanguage, ltr, setRtl } from "./direction";

const FSI = "\u2068";
const LRI = "\u2066";
const PDI = "\u2069";

afterEach(() => setRtl(false));

test("Arabic runs from right to left, the others don't", () => {
  expect(isRtlLanguage("ar")).toBe(true);
  expect(["en", "ru", "zh-Hans", "en-XA"].some(isRtlLanguage)).toBe(false);
});

test("in a left-to-right interface, only right-to-left names are marked", () => {
  expect(isolate("Ubuntu 26.04")).toBe("Ubuntu 26.04");
  expect(isolate("שלום 2026")).toBe(`${FSI}שלום 2026${PDI}`);
  expect(isolate("")).toBe("");
});

test("in a right-to-left one, every name is, once", () => {
  setRtl(true);
  expect(isolate("Ubuntu 26.04")).toBe(`${FSI}Ubuntu 26.04${PDI}`);
  expect(isolate(isolate("Ubuntu"))).toBe(isolate("Ubuntu"));
});

test("a path reads from the left, even one that starts with an Arabic folder", () => {
  for (const path of ["/أفلام/2026", "C:\\أفلام", "\\\\nas\\أفلام", "https://example.com/أفلام"]) {
    expect(isolate(path)).toBe(`${LRI}${path}${PDI}`);
  }
});

test("sizes keep their unit on the right, and stay plain in English", () => {
  expect(formatBytes(1536)).toBe("1.50 KiB");
  setRtl(true);
  expect(formatBytes(1536)).toBe(`${LRI}1.50 KiB${PDI}`);
  expect(ltr("45 ث")).toBe("45 ث");
});

test("arrows point the way one reads", () => {
  expect(forwardArrow()).toBe("→");
  setRtl(true);
  expect(forwardArrow()).toBe("←");
});

test("messages isolate the texts put in them, and leave numbers alone", () => {
  const i18n = setupI18n({ locale: "en", messages: { en: { m: [["name"], " (", ["n"], ")"] } } });
  isolateValues(i18n);
  expect(i18n._("m", { name: "Ubuntu", n: 3 })).toBe("Ubuntu (3)");
  expect(i18n._("m", { name: "שלום", n: 3 })).toBe(`${FSI}שלום${PDI} (3)`);
  expect(i18n._({ id: "m", values: { name: "שלום", n: 3 } })).toBe(`${FSI}שלום${PDI} (3)`);
  expect(i18n.t("m", { name: "שלום", n: 3 })).toBe(`${FSI}שלום${PDI} (3)`);
});

test("technical terms in Arabic text stay in one piece, without the sentence's punctuation", () => {
  const mark = (text: string) => isolateTerms({ m: text })["m"];
  const [open, close] = [LRI, PDI];
  expect(mark("ملف .torrent: افتح")).toBe(`ملف ${open}.torrent${close}: افتح`);
  expect(mark("شغّل apitorrentd --version.")).toBe(`شغّل ${open}apitorrentd --version${close}.`);
  expect(mark("القرص C: و(*.iso)")).toBe(`القرص ${open}C:${close} و(${open}*.iso${close})`);
  expect(mark("<0>/srv/media</0> أو <1/>")).toBe(`<0>${open}/srv/media${close}</0> أو <1/>`);
  expect(mark("تابع. .nzb (ملف)")).toBe(`تابع. ${open}.nzb${close} (ملف)`);
  expect(mark("واجهة Web UI في Deluge.")).toBe("واجهة Web UI في Deluge.");
});

test("a message that is only an amount reads from the left as a whole", () => {
  expect(isolateTerms({ m: [["size"], "/s"] })["m"]).toEqual([LRI, ["size"], "/s", PDI]);
  expect(isolateTerms({ m: [["name"], ": ", ["size"]] })["m"]).toEqual([["name"], ": ", ["size"]]);
});

test("so do those in a plural, and names of values aren't touched", () => {
  const message = ["ملفات ", ["n-1", "plural", { offset: 0, one: ["#", " .nzb"], other: "*.nzb" }], ["d", "date", "a-b"]];
  expect(isolateTerms({ m: message } as never)["m"] as unknown).toEqual([
    "ملفات ",
    ["n-1", "plural", { offset: 0, one: ["#", ` ${LRI}.nzb${PDI}`], other: `${LRI}*.nzb${PDI}` }],
    ["d", "date", "a-b"],
  ]);
});

test("from right to left, menus open to the left of the pointer, and submenus to the left of their menu", () => {
  const screen = { width: 1000, height: 800 };
  const menu = { width: 200, height: 100 };
  setRtl(true);
  expect(clampMenuPosition({ x: 500, y: 100 }, menu, screen)).toEqual({ x: 300, y: 100 });
  expect(clampMenuPosition({ x: 100, y: 100 }, menu, screen)).toEqual({ x: 100, y: 100 });
  const item = { left: 300, right: 500, top: 105, bottom: 130 };
  expect(submenuPosition(item, menu, screen)).toEqual({ x: 102, y: 100 });
  expect(submenuPosition({ ...item, left: 100, right: 300 }, menu, screen)).toEqual({ x: 298, y: 100 });
});
