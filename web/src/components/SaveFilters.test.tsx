import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import { filtersOf, type SavedFilters } from "../state/savedFilters";
import type { View } from "../state/torrents";
import { SaveFilters, type SavedFilterForm } from "./SaveFilters";

const noop = () => {};
const VIEW: View = { filter: "seeding", label: "tv", search: "", sort: { key: "name", descending: false } };

function show(view: View, form: SavedFilterForm, list: SavedFilters["list"], picked: number | null = null): string {
  const never = () => Promise.reject(new Error("not called"));
  return renderToStaticMarkup(
    <SaveFilters
      view={view}
      saved={{ list, create: never, change: never, remove: never }}
      picked={picked}
      onPicked={noop}
      form={form}
      onForm={noop}
    />,
  );
}

describe("SaveFilters", () => {
  const list = [{ id: 7, name: "Seeding TV", filters: filtersOf(VIEW) }];
  const other = { ...VIEW, label: "films" };

  test("filters that aren't saved can be, once the server says it keeps them", () => {
    expect(show(VIEW, null, null)).toBe("");
    expect(show(VIEW, null, [])).toContain("Save these filters…");
  });

  test("saved ones show their name, with rename and delete", () => {
    const html = show(VIEW, null, list);
    expect(html).toContain("Saved as <b dir=\"auto\">Seeding TV</b>");
    expect(html).toContain("Rename…");
    expect(html).toContain("Delete…");
    expect(html).not.toContain("Save these filters…");
  });

  test("deleting asks first", () => {
    const html = show(VIEW, "delete", list);
    expect(html).toContain("Delete <b dir=\"auto\">Seeding TV</b>? The torrents stay.");
    expect(html).toContain("Keep it");
  });

  test("after changing a saved one, saving offers to replace it", () => {
    const html = show(other, "save", list, 7);
    expect(html).toContain('value="Seeding TV"');
    expect(html).toContain(">Replace</button>");
    expect(show(other, "save", list)).toContain(">Save</button>");
  });
});
