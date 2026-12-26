// The Settings page's building blocks: a card of rows, one row per setting (label and a
// line of description beside the control), number and rate inputs that keep what you type,
// switches, and radio cards for choices that need a sentence each.

import { t as tr } from "@lingui/core/macro";
import { Children, useEffect, useId, useState, type ReactNode } from "react";

import { sameTiers, tiersFromText, tiersToText } from "../components/trackerTiers";
import { formatRate } from "../format";
import type { CardId } from "./cards";
import { RATE_UNIT_BYTES, parseAmount, parseLabels, parseLines, pickRateUnit, rateFrom, rateIn, type RateUnit } from "./model";

/** A titled group of settings rows. With an `id`, `showCard` can lead there. */
export function SettingCard({ id, title, description, children, footer }: { id?: CardId; title?: string; description?: ReactNode; children?: ReactNode; footer?: ReactNode }) {
  return (
    <section className="s-card" id={id} tabIndex={id && -1} aria-label={id && title}>
      {(title || description) && (
        <header className="s-card-head">
          {title && <h3>{title}</h3>}
          {description && <p className="muted">{description}</p>}
        </header>
      )}
      {Children.toArray(children).length > 0 && <div className="s-card-body">{children}</div>}
      {footer && <footer className="s-card-foot">{footer}</footer>}
    </section>
  );
}

/** One setting: its label and description, and the control. */
export function SettingRow({
  label,
  description,
  htmlFor,
  children,
  wide = false,
}: {
  label: ReactNode;
  description?: ReactNode;
  /** The control's id, so the label focuses it. */
  htmlFor?: string;
  children: ReactNode;
  /** The control takes the row's full width under the label (lists, long inputs). */
  wide?: boolean;
}) {
  return (
    <div className={`s-row${wide ? " s-row-wide" : ""}`}>
      <div className="s-row-text">
        {htmlFor ? (
          <label className="s-row-label" htmlFor={htmlFor}>
            {label}
          </label>
        ) : (
          <div className="s-row-label">{label}</div>
        )}
        {description && <div className="s-row-desc">{description}</div>}
      </div>
      <div className="s-row-control">{children}</div>
    </div>
  );
}

function formatAmount(n: number): string {
  return n === 0 ? "" : String(n);
}

/** A non-negative number typed as text (no spinner, no scroll-wheel changes); empty is 0. */
export function AmountInput({
  id,
  value,
  onChange,
  unit,
  placeholder = "0",
  max,
  integer = true,
  label,
}: {
  id?: string;
  value: number;
  onChange: (v: number) => void;
  /** Shown after the number, inside the box. */
  unit?: string;
  placeholder?: string;
  max?: number;
  integer?: boolean;
  /** For screen readers when no row label points here. */
  label?: string;
}) {
  const [text, setText] = useState(() => formatAmount(value));
  const parse = (t: string) => {
    const n = parseAmount(t);
    const whole = integer ? Math.floor(n) : n;
    return max === undefined ? whole : Math.min(max, whole);
  };
  // A change from outside (Discard, a preset) replaces the text; typing doesn't.
  useEffect(() => {
    if (parse(text) !== value) setText(formatAmount(value));
  }, [value]);
  const bad = text.trim() !== "" && !/^\d*([.,]\d*)?$/.test(text.trim());
  return (
    <span className={`s-amount${bad ? " invalid" : ""}`}>
      <input
        id={id}
        type="text"
        inputMode={integer ? "numeric" : "decimal"}
        autoComplete="off"
        aria-label={label}
        aria-invalid={bad || undefined}
        value={text}
        placeholder={placeholder}
        onChange={(e) => {
          setText(e.target.value);
          onChange(parse(e.target.value));
        }}
        onBlur={() => {
          if (!bad) setText(formatAmount(value));
        }}
      />
      {unit && <span className="s-unit">{unit}</span>}
    </span>
  );
}

/** A list typed comma-separated; the text is kept as typed, so a comma doesn't vanish. */
export function ListInput({ id, value, onChange, placeholder }: { id: string; value: string[]; onChange: (v: string[]) => void; placeholder?: string }) {
  const [text, setText] = useState(value.join(", "));
  useEffect(() => {
    if (parseLabels(text).join("\n") !== value.join("\n")) setText(value.join(", "));
  }, [value]);
  return (
    <input
      id={id}
      className="s-text"
      value={text}
      placeholder={placeholder}
      spellCheck={false}
      autoComplete="off"
      onChange={(e) => {
        setText(e.target.value);
        onChange(parseLabels(e.target.value));
      }}
    />
  );
}

/** A list typed one per line; the text is kept as typed, so a new line doesn't vanish. */
export function LinesInput({ id, value, onChange, placeholder }: { id: string; value: string[]; onChange: (v: string[]) => void; placeholder?: string }) {
  const [text, setText] = useState(value.join("\n"));
  useEffect(() => {
    if (parseLines(text).join("\n") !== value.join("\n")) setText(value.join("\n"));
  }, [value]);
  return (
    <textarea
      id={id}
      className="s-text"
      rows={Math.min(12, Math.max(3, text.split("\n").length))}
      value={text}
      placeholder={placeholder}
      spellCheck={false}
      autoComplete="off"
      onChange={(e) => {
        setText(e.target.value);
        onChange(parseLines(e.target.value));
      }}
    />
  );
}

/** Tracker tiers: a URL per line, a blank line between tiers. */
export function TiersInput({ id, value, onChange }: { id: string; value: string[][]; onChange: (v: string[][]) => void }) {
  const [text, setText] = useState(() => tiersToText(value));
  useEffect(() => {
    if (!sameTiers(tiersFromText(text), value)) setText(tiersToText(value));
  }, [value]);
  return (
    <textarea
      id={id}
      className="s-text"
      rows={Math.min(12, Math.max(3, text.split("\n").length))}
      value={text}
      placeholder="udp://tracker.example.org:6969/announce"
      spellCheck={false}
      autoComplete="off"
      onChange={(e) => {
        setText(e.target.value);
        onChange(tiersFromText(e.target.value));
      }}
    />
  );
}

const RATE_UNIT_LABEL: Record<RateUnit, string> = { KiB: tr`KiB/s`, MiB: tr`MiB/s` };

/** A rate in bytes per second, typed in KiB/s or MiB/s; empty is 0 (unlimited, or off). */
export function RateInput({
  id,
  value,
  onChange,
  placeholder = tr`Unlimited`,
  label,
}: {
  id?: string;
  value: number;
  onChange: (bytesPerSecond: number) => void;
  placeholder?: string;
  label?: string;
}) {
  const [unit, setUnit] = useState<RateUnit>(() => pickRateUnit(value));
  const [text, setText] = useState(() => formatAmount(rateIn(value, unit)));
  useEffect(() => {
    if (rateFrom(parseAmount(text), unit) !== value) {
      const u = pickRateUnit(value);
      setUnit(u);
      setText(formatAmount(rateIn(value, u)));
    }
  }, [value]);
  const bad = text.trim() !== "" && !/^\d*([.,]\d*)?$/.test(text.trim());
  return (
    <span className={`s-amount s-rate${bad ? " invalid" : ""}`}>
      <input
        id={id}
        type="text"
        inputMode="decimal"
        autoComplete="off"
        aria-label={label}
        aria-invalid={bad || undefined}
        value={text}
        placeholder={placeholder}
        onChange={(e) => {
          setText(e.target.value);
          onChange(rateFrom(parseAmount(e.target.value), unit));
        }}
      />
      <span className="s-units" role="group" aria-label={tr`Unit`}>
        {(Object.keys(RATE_UNIT_BYTES) as RateUnit[]).map((u) => (
          <button
            key={u}
            type="button"
            aria-pressed={u === unit}
            onClick={() => {
              // The number stays; it now means the new unit.
              setUnit(u);
              onChange(rateFrom(parseAmount(text), u));
            }}
          >
            {RATE_UNIT_LABEL[u]}
          </button>
        ))}
      </span>
    </span>
  );
}

/** "Unlimited", "Off", or the rate in words, for a row's description. */
export function rateWords(bytesPerSecond: number, zero: string): string {
  return bytesPerSecond > 0 ? formatRate(bytesPerSecond) : zero;
}

/** An on/off setting: the whole row is the label; the switch sits where controls go. */
export function ToggleRow({
  label,
  description,
  checked,
  onChange,
  disabled = false,
  children,
}: {
  label: ReactNode;
  description?: ReactNode;
  checked: boolean;
  onChange: (v: boolean) => void;
  disabled?: boolean;
  /** Settings that only apply while it's on, shown under it. */
  children?: ReactNode;
}) {
  const id = useId();
  return (
    <>
      <div className={`s-row s-toggle-row${disabled ? " disabled" : ""}`}>
        <div className="s-row-text">
          <label className="s-row-label" htmlFor={id}>
            {label}
          </label>
          {description && <div className="s-row-desc">{description}</div>}
        </div>
        <div className="s-row-control">
          <input id={id} type="checkbox" role="switch" className="s-switch" checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
        </div>
      </div>
      {checked && children && <div className="s-nested">{children}</div>}
    </>
  );
}

export type Choice<T extends string> = { value: T; label: string; description?: ReactNode; tone?: "warn" };

/** One of a few choices, each with its consequence spelled out. */
export function ChoiceCards<T extends string>({
  value,
  options,
  onChange,
  label,
  columns = 1,
}: {
  value: T;
  options: readonly Choice<T>[];
  onChange: (v: T) => void;
  /** The group's accessible name. */
  label: string;
  columns?: 1 | 2 | 3;
}) {
  const name = useId();
  return (
    <div className={`s-choices s-choices-${columns}`} role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <label key={o.value} className={`s-choice${o.value === value ? " picked" : ""}${o.tone === "warn" ? " warn" : ""}`}>
          <input type="radio" name={name} value={o.value} checked={o.value === value} onChange={() => onChange(o.value)} />
          <span className="s-choice-text">
            <span className="s-choice-label">{o.label}</span>
            {o.description && <span className="s-choice-desc">{o.description}</span>}
          </span>
        </label>
      ))}
    </div>
  );
}

/** Any number of choices, drawn like `ChoiceCards`. They keep the order they were picked in. */
export function CheckCards({
  value,
  options,
  onChange,
  label,
  columns = 1,
}: {
  value: readonly string[];
  options: readonly Choice<string>[];
  onChange: (v: string[]) => void;
  /** The group's accessible name. */
  label: string;
  columns?: 1 | 2 | 3;
}) {
  return (
    <div className={`s-choices s-choices-${columns}`} role="group" aria-label={label}>
      {options.map((o) => {
        const picked = value.includes(o.value);
        return (
          <label key={o.value} className={`s-choice${picked ? " picked" : ""}${o.tone === "warn" ? " warn" : ""}`}>
            <input
              type="checkbox"
              value={o.value}
              checked={picked}
              onChange={() => onChange(picked ? value.filter((v) => v !== o.value) : [...value, o.value])}
            />
            <span className="s-choice-text">
              <span className="s-choice-label">{o.label}</span>
              {o.description && <span className="s-choice-desc">{o.description}</span>}
            </span>
          </label>
        );
      })}
    </div>
  );
}

/** A short note in a section: what applies when, or a caution. */
export function Note({ tone = "info", children }: { tone?: "info" | "warn"; children: ReactNode }) {
  return <div className={`s-note s-note-${tone}`}>{children}</div>;
}

/** An empty list, said plainly. */
export function Empty({ children }: { children: ReactNode }) {
  return <p className="s-empty">{children}</p>;
}
