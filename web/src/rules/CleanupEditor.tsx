// Creating or changing a clean-up rule: which torrents, what to do with them, and a preview of
// the torrents that match now.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState, type FormEvent, type ReactNode } from "react";

import { said } from "../i18n/said";
import { request } from "../api/client";
import type { CleanupAction } from "../api/generated/CleanupAction";
import type { CleanupSpec } from "../api/generated/CleanupSpec";
import type { CleanupWhen } from "../api/generated/CleanupWhen";
import type { DryRun } from "../api/generated/DryRun";
import type { RuleSpec } from "../api/generated/RuleSpec";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { describeError } from "../auth/flow";
import { TagField } from "../components/TagField";
import { withTags } from "../state/tags";
import { rulesApi } from "./api";
import { ACTIONS, ORDERS, cleanupProblems } from "./cleanup";
import { CleanupPreview } from "./CleanupPreview";

export type CleanupRule = RuleSpec & { cleanup: CleanupSpec };

const GIB = 1024 ** 3;
const HOUR = 60;
const DAY = 24 * HOUR;

/** A number that may be left out. `per` is how many of the kept unit one of the shown is. */
function Amount({
  sentence,
  name,
  value,
  per = 1,
  whole = true,
  least = 0,
  onChange,
}: {
  /** The whole condition, around its input. */
  sentence: (input: ReactNode) => ReactNode;
  /** For screen readers: the whole condition. */
  name: string;
  value: number | null;
  per?: number;
  /** Whether the kept number is a whole one. */
  whole?: boolean;
  /** The smallest number that means something; anything below it is none. */
  least?: number;
  onChange: (v: number | null) => void;
}) {
  const [text, setText] = useState(value === null ? "" : String(Number((value / per).toFixed(2))));
  return (
    <label className="cleanup-amount">
      {sentence(
        <input
          type="number"
          aria-label={name}
          min={0}
          step="any"
          inputMode="decimal"
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            const typed = e.target.value.trim() === "" ? Number.NaN : Number(e.target.value) * per;
            const n = whole ? Math.round(typed) : typed;
            onChange(Number.isFinite(n) && n >= least ? n : null);
          }}
        />,
      )}
    </label>
  );
}

function Choice<T extends string>({
  name,
  options,
  value,
  onChange,
}: {
  name: string;
  options: { value: T; text: string }[];
  value: T;
  onChange: (v: T) => void;
}) {
  return (
    <div className="segmented cleanup-choice" role="radiogroup" aria-label={name}>
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          aria-checked={o.value === value}
          className={o.value === value ? "active" : ""}
          onClick={() => onChange(o.value)}
        >
          {o.text}
        </button>
      ))}
    </div>
  );
}

/** The labels, tags, and trackers there are, to pick from. */
function useKnown() {
  const [known, setKnown] = useState<{ labels: string[]; tags: string[]; trackers: string[] }>({
    labels: [],
    tags: [],
    trackers: [],
  });
  useEffect(() => {
    let current = true;
    const distinct = (all: (string | null)[]) =>
      [...new Set(all.filter((x): x is string => !!x))].sort((a, b) => a.localeCompare(b));
    // Without them everything can still be typed.
    request<TorrentSummary[]>("GET", "/torrents").then(
      (list) => {
        if (!current) return;
        setKnown({
          labels: distinct(list.map((x) => x.label)),
          tags: distinct(list.flatMap((x) => x.tags ?? [])),
          trackers: distinct(list.flatMap((x) => x.trackers ?? [])),
        });
      },
      (e: unknown) => console.warn("no suggestions:", e),
    );
    return () => {
      current = false;
    };
  }, []);
  return known;
}

export function CleanupEditor({
  id,
  initial,
  onSaved,
  onCancel,
}: {
  /** The saved rule's id; null for a new one. */
  id: string | null;
  initial: CleanupRule;
  onSaved: () => void;
  onCancel: () => void;
}) {
  const [name, setName] = useState(initial.name);
  const [spec, setSpec] = useState(initial.cleanup);
  const [dry, setDry] = useState<{ of: string; run: DryRun } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const known = useKnown();
  const { when, action } = spec;
  const change = (w: Partial<CleanupWhen>) => setSpec((s) => ({ ...s, when: { ...s.when, ...w } }));
  const rule: CleanupRule = { ...initial, name: name.trim(), cleanup: spec };

  const list = (key: "labels" | "tags" | "withoutTags" | "trackers", what?: "label" | "tracker") => (
    <TagField
      what={what}
      tags={when[key].filter((x) => x !== "")}
      suggestions={key === "withoutTags" ? known.tags : known[key]}
      onAdd={(more) => setSpec((s) => ({ ...s, when: { ...s.when, [key]: withTags(s.when[key], more) } }))}
      onRemove={(x) => setSpec((s) => ({ ...s, when: { ...s.when, [key]: s.when[key].filter((y) => y !== x) } }))}
    />
  );

  function pick(kind: CleanupAction["kind"]) {
    const actions: Record<CleanupAction["kind"], CleanupAction> = {
      stop: { kind: "stop" },
      label: { kind: "label", label: null },
      tag: { kind: "tag", tags: [] },
      remove: { kind: "remove" },
      removeWithFiles: { kind: "removeWithFiles" },
    };
    if (kind !== action.kind) setSpec((s) => ({ ...s, action: actions[kind] }));
  }

  /** Whether the rule can be sent; if not, says why. */
  function fine(r: CleanupRule): boolean {
    const wrong = cleanupProblems(r);
    setError(wrong.length ? wrong.join(" ") : null);
    return wrong.length === 0;
  }

  async function preview() {
    if (!fine({ ...rule, name: rule.name || "-" })) return;
    try {
      setDry({ of: JSON.stringify(spec), run: await rulesApi.dryRun(rule, id) });
    } catch (e) {
      setError(describeError(e));
    }
  }

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!fine(rule)) return;
    setBusy(true);
    try {
      if (id) await rulesApi.update(id, rule);
      else await rulesApi.create(rule);
      onSaved();
    } catch (err) {
      setError(describeError(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="account-section rule-editor" onSubmit={(e) => void save(e)}>
      <h2>{id ? t`Change “${{ name: initial.name }}”` : t`New clean-up rule`}</h2>
      <label className="field">
        <span><Trans>Name</Trans></span>
        <input value={name} required maxLength={200} onChange={(e) => setName(e.target.value)} />
      </label>

      <h3><Trans>Which torrents</Trans></h3>
      <p className="muted rule-hint">
        <Trans>A torrent matches when everything you fill in here is true. Leave the rest empty.</Trans>
      </p>
      <div className="cleanup-amounts">
        <Amount
          sentence={(input) => <Trans>Ratio of at least {input}</Trans>}
          name={t`Ratio of at least`}
          value={when.ratio}
          whole={false}
          least={Number.MIN_VALUE}
          onChange={(ratio) => change({ ratio })}
        />
        <Amount
          sentence={(input) => <Trans>Seeded for {input} hours</Trans>}
          name={t`Seeded for this many hours`}
          value={when.seedMinutes}
          per={HOUR}
          least={1}
          onChange={(seedMinutes) => change({ seedMinutes })}
        />
        <Amount
          sentence={(input) => <Trans>No upload for {input} hours of seeding</Trans>}
          name={t`No upload for this many hours of seeding`}
          value={when.idleMinutes}
          per={HOUR}
          least={1}
          onChange={(idleMinutes) => change({ idleMinutes })}
        />
        <Amount
          sentence={(input) => <Trans>Added {input} days ago or longer</Trans>}
          name={t`Added this many days ago or longer`}
          value={when.ageMinutes}
          per={DAY}
          least={1}
          onChange={(ageMinutes) => change({ ageMinutes })}
        />
        <Amount
          sentence={(input) => <Trans>At least {input} GiB big</Trans>}
          name={t`At least this many GiB big`}
          value={when.minSize}
          per={GIB}
          least={1}
          onChange={(minSize) => change({ minSize })}
        />
        <Amount
          sentence={(input) => <Trans>At most {input} GiB big</Trans>}
          name={t`At most this many GiB big`}
          value={when.maxSize}
          per={GIB}
          least={1}
          onChange={(maxSize) => change({ maxSize })}
        />
        <Amount
          sentence={(input) => <Trans>Its drive has less than {input} GiB free</Trans>}
          name={t`Its drive has less than this many GiB free`}
          value={when.freeBelow}
          per={GIB}
          least={1}
          onChange={(freeBelow) => change({ freeBelow })}
        />
        <Amount
          sentence={(input) => <Trans>Its trackers have said it isn't registered for {input} hours</Trans>}
          name={t`Its trackers have said it isn't registered for this many hours`}
          value={when.unregisteredMinutes}
          per={HOUR}
          onChange={(unregisteredMinutes) => change({ unregisteredMinutes })}
        />
      </div>
      {when.unregisteredMinutes !== null && (
        <p className="muted rule-hint">
          <Trans>
            A tracker that is down doesn't count, and all of a torrent's trackers have to agree. Give it at least an
            hour: trackers sometimes lose track of torrents for a while.
          </Trans>
        </p>
      )}
      <div className="field">
        <span><Trans>With one of these labels</Trans></span>
        {list("labels", "label")}
        <label className="check">
          <input
            type="checkbox"
            checked={when.labels.includes("")}
            onChange={(e) => change({ labels: e.target.checked ? ["", ...when.labels] : when.labels.filter((l) => l !== "") })}
          />
          <Trans>Or with no label</Trans>
        </label>
      </div>
      <div className="field">
        <span><Trans>With any of these tags</Trans></span>
        {list("tags")}
      </div>
      <div className="field">
        <span><Trans>But with none of these tags</Trans></span>
        {list("withoutTags")}
      </div>
      <div className="field">
        <span><Trans>From any of these trackers</Trans></span>
        {list("trackers", "tracker")}
      </div>
      <label className="check">
        <input type="checkbox" checked={when.unfinished} onChange={(e) => change({ unfinished: e.target.checked })} />
        <Trans>Include unfinished torrents</Trans>
      </label>

      <h3><Trans>What to do with them</Trans></h3>
      <Choice
        name={t`What to do with them`}
        options={ACTIONS.map((a) => ({ value: a.kind, text: a.text }))}
        value={action.kind}
        onChange={pick}
      />
      {action.kind === "label" && (
        <label className="field">
          <span>
            <Trans>New label <span className="muted">(leave empty to clear the label)</span></Trans>
          </span>
          <input
            value={action.label ?? ""}
            maxLength={100}
            list="cleanup-labels"
            onChange={(e) => setSpec((s) => ({ ...s, action: { kind: "label", label: e.target.value || null } }))}
          />
          <datalist id="cleanup-labels">
            {known.labels.map((l) => (
              <option key={l} value={l} />
            ))}
          </datalist>
        </label>
      )}
      {action.kind === "tag" && (
        <div className="field">
          <span><Trans>Tags to add</Trans></span>
          <TagField
            tags={action.tags}
            suggestions={known.tags}
            onAdd={(more) => setSpec((s) => ({ ...s, action: { kind: "tag", tags: withTags(action.tags, more) } }))}
            onRemove={(x) => setSpec((s) => ({ ...s, action: { kind: "tag", tags: action.tags.filter((y) => y !== x) } }))}
          />
        </div>
      )}
      {action.kind === "removeWithFiles" && (
        <p className="muted rule-hint">
          <Trans>
            Files can be put back from the trash, and their space isn&apos;t freed until the trash is emptied. Files another
            torrent uses stay where they are.
          </Trans>
        </p>
      )}
      {action.kind === "removeWithFiles" && when.freeBelow !== null && (
        <>
          <p className="muted rule-hint">
            <Trans>
              It stops once free space plus what's in the trash reaches your target. Which torrents should go first?
            </Trans>
          </p>
          <Choice
            name={t`Which torrents go first`}
            options={ORDERS}
            value={spec.first}
            onChange={(first) => setSpec((s) => ({ ...s, first }))}
          />
        </>
      )}

      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      <p className="muted rule-hint">
        <Trans>
          The rule stays off until you turn it on. Changing which torrents it matches or what it does turns it off again.
        </Trans>
      </p>
      <div className="actions start">
        <button type="submit" className="primary" disabled={busy}>
          {id ? t`Save` : t`Create`}
        </button>
        <button type="button" disabled={busy} onClick={() => void preview()}>
          <Trans>Show what matches now</Trans>
        </button>
        <button type="button" onClick={onCancel}>
          <Trans>Cancel</Trans>
        </button>
      </div>
      {dry && dry.of === JSON.stringify(spec) && <CleanupPreview dry={dry.run} action={action} />}
    </form>
  );
}
