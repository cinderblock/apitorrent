/** Which table columns show, and in what order. Remembered per browser. */

export interface ColumnPrefs {
  /** Every column id, in display order (hidden ones keep their place). */
  order: string[];
  /** Ids turned off. */
  hidden: string[];
  /** User-resized column widths in pixels, keyed by column id. */
  widths?: Record<string, number>;
}

export const MIN_COLUMN_WIDTH = 44;
export const MAX_COLUMN_WIDTH = 960;

export interface ColumnInfo {
  id: string;
  /** Shown unless the user turns it off. */
  defaultVisible: boolean;
  /** Can't be turned off (the name column). */
  required?: boolean;
}

export function defaultPrefs(all: readonly ColumnInfo[]): ColumnPrefs {
  return { order: all.map((c) => c.id), hidden: all.filter((c) => !c.defaultVisible && !c.required).map((c) => c.id) };
}

/**
 * Saved prefs made to fit the columns this build has: unknown and duplicate ids drop out,
 * and a column added since the prefs were saved goes after the column that precedes it in
 * the default order, with its default visibility. So an upgrade never hides a new column
 * by accident, or reshuffles the old ones.
 */
export function normalize(all: readonly ColumnInfo[], prefs: ColumnPrefs | null): ColumnPrefs {
  if (!prefs) return defaultPrefs(all);
  const byId = new Map(all.map((c) => [c.id, c]));
  const order = prefs.order.filter((id, i) => byId.has(id) && prefs.order.indexOf(id) === i);
  const hidden = new Set(prefs.hidden.filter((id) => byId.has(id) && !byId.get(id)!.required));
  all.forEach((c, i) => {
    if (order.includes(c.id)) return;
    const after = i === 0 ? -1 : order.indexOf(all[i - 1]!.id);
    order.splice(after + 1, 0, c.id);
    if (!c.defaultVisible && !c.required) hidden.add(c.id);
  });
  const widths: Record<string, number> = {};
  if (prefs.widths) {
    for (const [id, w] of Object.entries(prefs.widths)) {
      if (byId.has(id) && typeof w === "number" && Number.isFinite(w) && w >= MIN_COLUMN_WIDTH) {
        widths[id] = Math.round(Math.min(MAX_COLUMN_WIDTH, w));
      }
    }
  }
  const out: ColumnPrefs = { order, hidden: order.filter((id) => hidden.has(id)) };
  if (Object.keys(widths).length > 0) out.widths = widths;
  return out;
}

/** The ids to show, in order. */
export function visibleColumns(all: readonly ColumnInfo[], prefs: ColumnPrefs | null): string[] {
  const p = normalize(all, prefs);
  return p.order.filter((id) => !p.hidden.includes(id));
}

/** Show or hide one column. Required columns stay. */
export function toggleColumn(all: readonly ColumnInfo[], prefs: ColumnPrefs | null, id: string): ColumnPrefs {
  const p = normalize(all, prefs);
  if (all.find((c) => c.id === id)?.required) return p;
  const hidden = p.hidden.includes(id) ? p.hidden.filter((x) => x !== id) : [...p.hidden, id];
  return { ...p, hidden: p.order.filter((x) => hidden.includes(x)) };
}

/** Move a column past its visible neighbour: left (-1) or right (+1). */
export function moveColumn(all: readonly ColumnInfo[], prefs: ColumnPrefs | null, id: string, by: -1 | 1): ColumnPrefs {
  const p = normalize(all, prefs);
  const visible = p.order.filter((x) => !p.hidden.includes(x));
  const i = visible.indexOf(id);
  const neighbour = visible[i + by];
  if (i < 0 || neighbour === undefined) return p;
  const order = [...p.order];
  const a = order.indexOf(id);
  const b = order.indexOf(neighbour);
  [order[a], order[b]] = [order[b]!, order[a]!];
  return { ...p, order };
}

/**
 * Move a column so it sits just before `before` (or last, for null), as dropped there by a
 * drag. Hidden columns keep their places among the others.
 */
export function placeColumn(all: readonly ColumnInfo[], prefs: ColumnPrefs | null, id: string, before: string | null): ColumnPrefs {
  const p = normalize(all, prefs);
  if (id === before || !p.order.includes(id) || (before !== null && !p.order.includes(before))) return p;
  const order = p.order.filter((x) => x !== id);
  const at = before === null ? order.length : order.indexOf(before);
  order.splice(at, 0, id);
  return { ...p, order, hidden: order.filter((x) => p.hidden.includes(x)) };
}

/** Save a resized width (in px) for one column, or clear it when `width` is null. */
export function resizeColumn(all: readonly ColumnInfo[], prefs: ColumnPrefs | null, id: string, width: number | null): ColumnPrefs {
  const p = normalize(all, prefs);
  if (!p.order.includes(id)) return p;
  const widths = { ...p.widths };
  if (width === null || !Number.isFinite(width)) {
    delete widths[id];
  } else {
    widths[id] = Math.round(Math.max(MIN_COLUMN_WIDTH, Math.min(MAX_COLUMN_WIDTH, width)));
  }
  const out: ColumnPrefs = { order: p.order, hidden: p.hidden };
  if (Object.keys(widths).length > 0) out.widths = widths;
  return out;
}

const KEY = "apitorrent.columns.v3";
const V2_KEY = "apitorrent.columns.v2";
const V1_KEY = "apitorrent.columns.v1";

/** Columns shown by default in v1 and hidden by default since; v1 prefs hide them once. */
const HIDDEN_SINCE_V2 = ["queuePosition"];

/** Prefs from storage, if they parse. */
export function parsePrefs(raw: string | null): ColumnPrefs | null {
  if (!raw) return null;
  try {
    const v = JSON.parse(raw) as Partial<ColumnPrefs> | null;
    const strings = (x: unknown): x is string[] => Array.isArray(x) && x.every((s) => typeof s === "string");
    if (v && strings(v.order) && strings(v.hidden)) {
      const out: ColumnPrefs = { order: v.order, hidden: v.hidden };
      if (v.widths && typeof v.widths === "object" && !Array.isArray(v.widths)) {
        const widths: Record<string, number> = {};
        for (const [k, val] of Object.entries(v.widths)) {
          if (typeof val === "number" && Number.isFinite(val)) widths[k] = val;
        }
        if (Object.keys(widths).length > 0) out.widths = widths;
      }
      return out;
    }
  } catch {
    // Unreadable: the defaults.
  }
  return null;
}

/** v1 prefs, brought up to v2: the columns v2 hides by default are hidden here too. */
export function migrateV1(prefs: ColumnPrefs): ColumnPrefs {
  return { order: prefs.order, hidden: [...new Set([...prefs.hidden, ...HIDDEN_SINCE_V2.filter((id) => prefs.order.includes(id))])] };
}

/**
 * v2 prefs, brought up to v3, where the status column shows the progress too: the progress
 * column hides if both were shown, and the status column goes back to its default width,
 * since one set for the status alone is too narrow.
 */
export function migrateV2(prefs: ColumnPrefs): ColumnPrefs {
  if (!prefs.order.includes("state") || prefs.hidden.includes("state")) return prefs;
  const out: ColumnPrefs = { order: prefs.order, hidden: prefs.order.includes("progress") ? [...new Set([...prefs.hidden, "progress"])] : prefs.hidden };
  const { state: _, ...widths } = prefs.widths ?? {};
  if (Object.keys(widths).length > 0) out.widths = widths;
  return out;
}

/** Saved prefs, or null. Storage can be missing or blocked (private windows). */
export function loadColumnPrefs(): ColumnPrefs | null {
  try {
    const current = parsePrefs(localStorage.getItem(KEY));
    if (current) return current;
    const v1 = parsePrefs(localStorage.getItem(V1_KEY));
    const v2 = parsePrefs(localStorage.getItem(V2_KEY)) ?? (v1 && migrateV1(v1));
    if (!v2) return null;
    const migrated = migrateV2(v2);
    localStorage.setItem(KEY, JSON.stringify(migrated));
    localStorage.removeItem(V2_KEY);
    localStorage.removeItem(V1_KEY);
    return migrated;
  } catch {
    // Blocked: use the defaults.
  }
  return null;
}

/** Remember prefs; null forgets them. */
export function saveColumnPrefs(prefs: ColumnPrefs | null): void {
  try {
    if (prefs) localStorage.setItem(KEY, JSON.stringify(prefs));
    else {
      localStorage.removeItem(KEY);
      localStorage.removeItem(V2_KEY);
      localStorage.removeItem(V1_KEY);
    }
  } catch {
    // Not remembered; the choice still applies until the page reloads.
  }
}
