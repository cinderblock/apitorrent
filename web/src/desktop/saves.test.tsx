import { describe, expect, test } from "bun:test";

import { renderToStaticMarkup } from "../../test/render";
import type { Save, SavesView } from "./bridge";
import { changesIn } from "./saves";
import { overview, SavesPanel, saveText } from "./SavesStatus";

const MIB = 1024 * 1024;

function save(id: number, extra: Partial<Save> = {}): Save {
  return { id, name: `file ${id}.7z`, state: "saving", done: 0, total: 100 * MIB, rate: 0, problem: null, ...extra };
}

const view = (rev: number, ...saves: Save[]): SavesView => ({ rev, atOnce: 3, temporaryNames: false, saves });

describe("the list of saves", () => {
  test("keeps the app's order, whichever moved last", () => {
    const noop = () => {};
    const html = renderToStaticMarkup(
      <SavesPanel
        saves={[save(9, { done: MIB }), save(2, { done: 50 * MIB }), save(5, { state: "queued", total: null })]}
        atOnce={2}
        temporaryNames
        actions={{ atOnce: noop, temporaryNames: noop, stop: noop, remove: noop, retry: noop, clear: noop }}
      />,
    );
    const at = [9, 2, 5].map((id) => html.indexOf(`>file ${id}.7z<`));
    expect(at.every((n) => n > 0)).toBe(true);
    expect(at).toEqual([...at].sort((a, b) => a - b));
    expect(html).toContain('aria-pressed="true">2<');
    expect(html).not.toContain("Clear saved");
    expect(html).toMatch(/<input[^>]*role="switch"[^>]*checked/);
  });

  test("deletes what was downloaded only where a button says so", () => {
    const noop = () => {};
    const buttons = (s: Save) => {
      const html = renderToStaticMarkup(
        <SavesPanel saves={[s]} atOnce={3} temporaryNames={false} actions={{ atOnce: noop, temporaryNames: noop, stop: noop, remove: noop, retry: noop, clear: noop }} />,
      );
      return [...html.matchAll(/<button[^>]*class="link"[^>]*>([^<]*)</g)].map((m) => m[1]);
    };
    for (const state of ["queued", "away", "saving", "retrying"] as const) {
      expect(buttons(save(1, { state, done: MIB }))).toEqual(["Pause"]);
    }
    // Resume is last, where Pause was.
    expect(buttons(save(1, { state: "stopped", done: MIB }))).toEqual(["Delete file", "Resume"]);
    expect(buttons(save(1, { state: "failed", done: MIB }))).toEqual(["Delete file", "Try again"]);
  });

  test("says how far each is, and why it isn't further", () => {
    expect(saveText(save(1, { done: 50 * MIB, rate: MIB }))).toBe("50.0% of 100 MiB · 1.00 MiB/s · 50s left");
    expect(saveText(save(1, { state: "queued", total: null }))).toBe("Queued");
    const problem = { status: 0, code: "", message: "could not reach the server: error sending request for url (http://127.0.0.1/)" };
    expect(saveText(save(1, { state: "retrying", done: 25 * MIB, problem }))).toBe(
      "Interrupted at 25.0% of 100 MiB · trying again · can't reach the server",
    );
    expect(saveText(save(1, { state: "stopped", done: 25 * MIB }))).toBe("Paused at 25.0% of 100 MiB");
    const known = { status: 409, code: "file_unfinished", message: "raw" };
    expect(saveText(save(1, { state: "failed", problem: known }))).toBe("Some of these files aren't finished yet.");
  });

  test("the status bar has the worst news", () => {
    const half = save(1, { done: 50 * MIB });
    expect(overview([half, save(2, { state: "queued", total: null })])).toEqual({ text: "Saving 2 files · 50.0%", tone: "default" });
    expect(overview([half, save(2, { state: "retrying" })]).tone).toBe("warn");
    expect(overview([save(3, { state: "failed" }), save(2, { state: "retrying" })])).toEqual({ text: "1 save failed", tone: "err" });
    expect(overview([save(1, { state: "done" })]).tone).toBe("ok");
    const stopped = save(4, { state: "stopped", done: MIB });
    expect(overview([half, stopped])).toEqual({ text: "Saving 1 file · 50.0%", tone: "default" });
    expect(overview([save(1, { state: "done" }), stopped])).toEqual({ text: "1 download paused", tone: "default" });
  });

  test("only what is new is announced", () => {
    const done = save(1, { state: "done" });
    const failed = save(2, { state: "failed" });
    expect(changesIn(view(-1), view(4, done, failed))).toEqual({ done: [], failed: [] });
    expect(changesIn(view(4, save(1), save(2)), view(5, done, failed))).toEqual({ done: [done], failed: [failed] });
    expect(changesIn(view(5, done, failed), view(6, done, failed))).toEqual({ done: [], failed: [] });
  });
});
