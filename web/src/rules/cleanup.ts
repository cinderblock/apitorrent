// Pure helpers for clean-up rules: a new one's defaults, and what a rule, its reasons, and what
// holds it back read like.

import { plural, t } from "@lingui/core/macro";

import { isolate } from "../i18n/direction";
import type { CleanupAction } from "../api/generated/CleanupAction";
import type { CleanupHold } from "../api/generated/CleanupHold";
import type { CleanupOrder } from "../api/generated/CleanupOrder";
import type { CleanupReason } from "../api/generated/CleanupReason";
import type { CleanupSpec } from "../api/generated/CleanupSpec";
import type { CleanupWhen } from "../api/generated/CleanupWhen";
import type { RuleSpec } from "../api/generated/RuleSpec";
import { formatBytes } from "../format";
import { capitalized, listAnd, listOr } from "../i18n/list";
import { newRule } from "./ruleForm";
import { formatNumber } from "../i18n/format";

export const NO_CONDITIONS: CleanupWhen = {
  ratio: null,
  seedMinutes: null,
  idleMinutes: null,
  ageMinutes: null,
  trackers: [],
  labels: [],
  tags: [],
  withoutTags: [],
  minSize: null,
  maxSize: null,
  freeBelow: null,
  unregisteredMinutes: null,
  unfinished: false,
};

export function newCleanupRule(): RuleSpec & { cleanup: CleanupSpec } {
  return {
    ...newRule(),
    enabled: false,
    cleanup: { when: NO_CONDITIONS, action: { kind: "stop" }, first: "oldest" },
  };
}

/** "45 min", "3 hours", "2.5 days" */
export function formatMinutes(minutes: number): string {
  const short = (n: number) => (Number.isInteger(n) ? n : Number(n.toFixed(1)));
  if (minutes < 60) return t`${minutes} min`;
  if (minutes < 48 * 60) return plural({ hours: short(minutes / 60) }, { one: "# hour", other: "# hours" });
  return t({ context: "after “for”", message: plural({ days: short(minutes / 60 / 24) }, { one: "# day", other: "# days" }) });
}

function formatRatio(ratio: number): string {
  return formatNumber(ratio, 2);
}

function labelName(label: string): string {
  return label === "" ? t`no label` : label;
}

/** The conditions of a rule, one each: "ratio of at least 2". */
export function conditions(w: CleanupWhen): string[] {
  const out: string[] = [];
  if (w.labels.length) out.push(t`label ${{ labels: listOr(w.labels.map(labelName)) }}`);
  if (w.tags.length) out.push(t`tagged ${{ tags: listOr(w.tags) }}`);
  if (w.withoutTags.length) out.push(t`not tagged ${{ tags: listOr(w.withoutTags) }}`);
  if (w.trackers.length) out.push(t`tracker ${{ trackers: listOr(w.trackers) }}`);
  if (w.ratio !== null) out.push(t`ratio of at least ${{ ratio: w.ratio }}`);
  if (w.seedMinutes !== null) out.push(t`seeded for ${{ time: formatMinutes(w.seedMinutes) }}`);
  if (w.idleMinutes !== null) out.push(t`no upload for ${{ time: formatMinutes(w.idleMinutes) }}`);
  if (w.ageMinutes !== null) out.push(t`added ${{ time: formatMinutes(w.ageMinutes) }} ago or longer`);
  if (w.minSize !== null) out.push(t`at least ${{ size: formatBytes(w.minSize) }}`);
  if (w.maxSize !== null) out.push(t`at most ${{ size: formatBytes(w.maxSize) }}`);
  if (w.unregisteredMinutes !== null) out.push(t`not registered with its tracker any more`);
  if (w.freeBelow !== null) out.push(t`less than ${{ size: formatBytes(w.freeBelow) }} free on its drive`);
  return out;
}

export const ORDERS: { value: CleanupOrder; text: string }[] = [
  { value: "oldest", text: t`Added first` },
  { value: "idlest", text: t`Longest without an upload` },
  { value: "ratio", text: t`Highest ratio` },
  { value: "largest", text: t`Largest` },
];

export const ACTIONS: { kind: CleanupAction["kind"]; text: string }[] = [
  { kind: "stop", text: t`Pause` },
  { kind: "label", text: t`Change the label` },
  { kind: "tag", text: t`Add tags` },
  { kind: "remove", text: t`Remove, keep the files` },
  { kind: "removeWithFiles", text: t`Remove, move files to the trash` },
];

/** What a rule does: "pause", "move to the trash". */
export function describeAction(a: CleanupAction): string {
  switch (a.kind) {
    case "stop":
      return t`pause`;
    case "label":
      return a.label ? t`set the label ${{ label: a.label }}` : t`take the label off`;
    case "tag":
      return plural({ count: a.tags.length }, { one: `add the tag ${{ tags: a.tags.map(isolate).join(", ") }}`, other: `add the tags ${{ tags: a.tags.map(isolate).join(", ") }}` });
    case "remove":
      return t`remove and keep the files`;
    case "removeWithFiles":
      return t`remove and move the files to the trash`;
  }
}

/** What a rule did with one torrent. */
export function describeDone(a: CleanupAction): string {
  switch (a.kind) {
    case "stop":
      return t`Paused`;
    case "label":
      return a.label ? t`Label set to ${{ label: a.label }}` : t`Label taken off`;
    case "tag":
      return t`Tagged ${{ tags: a.tags.map(isolate).join(", ") }}`;
    case "remove":
      return t`Removed, files kept`;
    case "removeWithFiles":
      return t`Removed, files in the trash`;
  }
}

/** One line about a clean-up rule: "Ratio of at least 2 and no upload for 3 days: pause". */
export function describeCleanup(c: CleanupSpec): string {
  const when = listAnd(conditions(c.when));
  const what = describeAction(c.action);
  const line = when ? t`${{ when: capitalized(when) }}: ${what}` : capitalized(what);
  return c.when.unfinished ? t`${line} · unfinished torrents too` : line;
}

export function describeReason(r: CleanupReason): string {
  switch (r.kind) {
    case "ratio":
      return t`ratio ${{ ratio: formatRatio(r.ratio) }}`;
    case "seeded":
      return t`seeded for ${{ time: formatMinutes(r.minutes) }}`;
    case "idle":
      return t`no upload for ${{ time: formatMinutes(r.minutes) }}`;
    case "age":
      return t`added ${{ time: formatMinutes(r.minutes) }} ago`;
    case "tracker":
      return t`tracker ${{ host: r.host }}`;
    case "label":
      return r.label ? t`label ${{ label: r.label }}` : t`no label`;
    case "tag":
      return t`tag ${{ tag: r.tag }}`;
    case "size":
      return formatBytes(r.bytes);
    case "freeSpace":
      return r.trash > 0
        ? t`${{ free: formatBytes(r.free) }} free, ${{ trash: formatBytes(r.trash) }} in the trash`
        : t`${{ free: formatBytes(r.free) }} free`;
    case "unregistered":
      return t`${{ host: r.host }} says “${{ message: r.message }}”, for ${{ time: formatMinutes(r.minutes) }} so far`;
  }
}

/** Why a rule leaves a torrent alone that matches. */
export function describeHold(h: CleanupHold): string {
  switch (h.kind) {
    case "busy":
      return t`Waits: its files are being checked or moved, or its file list isn't here yet`;
    case "error":
      return t`Left alone: it has an error`;
    case "otherClient":
      return t`Left alone: ${{ client: h.client }} still has it`;
    case "ageUnknown":
      return t`Left alone: nobody knows when it was added`;
    case "notRunning":
      return t`Left alone: it isn't running, so its trackers aren't being asked`;
    case "trackerSilent":
      return t`Waits: ${{ host: h.host }} hasn't said anything about it`;
    case "trackerRecent":
      return t`Waits: reported unregistered for ${{ time: formatMinutes(h.minutes) }} of ${{ of: formatMinutes(h.of) }}`;
    case "freeSpaceUnknown":
      return t`Left alone: its drive's free space isn't known (${{ error: h.error }})`;
    case "systemTrash":
      return t`Left alone: files go to this computer's own trash, so apitorrent can't measure how much space is in it`;
    case "freesNothing":
      return t`Left alone: its files are also used elsewhere on the drive, so removing it frees nothing`;
    case "enoughRoom":
      return t`Left alone: the torrents above already free enough space`;
    case "done":
      return t`Done before: not again while it still matches`;
    case "failed":
      return t`Didn't work (${{ error: h.error }}). It tries again in a few minutes`;
  }
}

/** Whether anything but `withoutTags` and `unfinished` is asked: the server refuses a rule that
 * would match everything. */
export function hasCondition(w: CleanupWhen): boolean {
  return conditions({ ...w, withoutTags: [] }).length > 0;
}

/** What's wrong with a clean-up rule before sending it, if anything the server would refuse. */
export function cleanupProblems(r: RuleSpec & { cleanup: CleanupSpec }): string[] {
  const { when, action } = r.cleanup;
  const out: string[] = [];
  if (!r.name.trim()) out.push(t`Give the rule a name.`);
  if (!hasCondition(when)) out.push(t`Add at least one condition (excluding tags isn't enough on its own), so the rule doesn't match every torrent.`);
  if (when.minSize !== null && when.maxSize !== null && when.minSize > when.maxSize) {
    out.push(t`The smallest size is above the largest.`);
  }
  if (action.kind === "tag" && action.tags.length === 0) out.push(t`Say which tags to add.`);
  if (action.kind === "remove" && when.freeBelow !== null) {
    out.push(t`Removing torrents and keeping their files frees no space. Move the files to the trash, or clear the free-space condition.`);
  }
  return out;
}
