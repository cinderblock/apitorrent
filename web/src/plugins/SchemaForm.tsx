// A form drawn from a plugin's settings schema. The schema subset (see settingsSchema.ts) is
// exactly what the server validates, so every field here has a widget and every rule the
// server applies has an input attribute where HTML has one.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useId, useState, type ReactNode } from "react";

import {
  editListSecret,
  emptyValue,
  generateToken,
  isSavedSecret,
  labelFor,
  parseNumber,
  type JsonSchema,
  type SecretEdit,
  type Values,
} from "./settingsSchema";

interface FieldProps {
  name: string;
  schema: JsonSchema;
  value: unknown;
  required: boolean;
  onChange: (value: unknown) => void;
}

function Help({ schema }: { schema: JsonSchema }) {
  return schema.description ? <small className="muted plugin-help" dir="auto">{schema.description}</small> : null;
}

function Field({ name, schema, value, required, onChange }: FieldProps) {
  const id = useId();
  const label = labelFor(name, schema);
  switch (schema.type) {
    case "boolean":
      return (
        <label className="plugin-check">
          <input type="checkbox" checked={value === true} onChange={(e) => onChange(e.target.checked)} />
          <span>{label}</span>
          <Help schema={schema} />
        </label>
      );
    case "integer":
    case "number": {
      const range = [
        schema.minimum !== undefined ? t`at least ${{ minimum: schema.minimum }}` : null,
        schema.maximum !== undefined ? t`at most ${{ maximum: schema.maximum }}` : null,
      ].filter(Boolean);
      return (
        <label className="field" htmlFor={id}>
          <span>
            {label}
            {range.length > 0 && <small className="muted"> ({range.join(", ")})</small>}
          </span>
          <input
            id={id}
            type="number"
            required={required}
            min={schema.minimum}
            max={schema.maximum}
            step={schema.type === "integer" ? 1 : "any"}
            value={typeof value === "number" ? value : ""}
            onChange={(e) => onChange(parseNumber(e.target.value, schema.type === "integer"))}
          />
          <Help schema={schema} />
        </label>
      );
    }
    case "string": {
      if (schema.enum) {
        return (
          <label className="field" htmlFor={id}>
            <span>{label}</span>
            <select id={id} value={String(value ?? "")} onChange={(e) => onChange(e.target.value)}>
              {schema.enum.map((o) => (
                <option key={String(o)} value={String(o)}>
                  {String(o)}
                </option>
              ))}
            </select>
            <Help schema={schema} />
          </label>
        );
      }
      const common = {
        id,
        required,
        minLength: schema.minLength,
        maxLength: schema.maxLength,
        value: typeof value === "string" ? value : "",
      };
      return (
        <label className="field" htmlFor={id}>
          <span>{label}</span>
          {schema.format === "multiline" ? (
            <textarea {...common} rows={4} onChange={(e) => onChange(e.target.value)} />
          ) : (
            <input
              {...common}
              type={schema.format === "uri" ? "url" : "text"}
              spellCheck={false}
              onChange={(e) => onChange(e.target.value)}
            />
          )}
          <Help schema={schema} />
        </label>
      );
    }
    case "array":
      return <ArrayField name={name} schema={schema} value={value} onChange={onChange} />;
    case "object":
      return (
        <fieldset className="plugin-fieldset">
          <legend>{label}</legend>
          <Help schema={schema} />
          <ObjectFields schema={schema} value={(value as Values) ?? {}} onChange={onChange} />
        </fieldset>
      );
  }
}

function ArrayField({ name, schema, value, onChange }: Omit<FieldProps, "required">) {
  const items = Array.isArray(value) ? value : [];
  const itemSchema = schema.items!;
  const label = labelFor(name, schema);
  const full = schema.maxItems !== undefined && items.length >= schema.maxItems;

  // A list of fixed choices is a set of checkboxes.
  if (itemSchema.type === "string" && itemSchema.enum) {
    return (
      <fieldset className="plugin-fieldset">
        <legend>{label}</legend>
        {itemSchema.enum.map((o) => (
          <label key={String(o)} className="plugin-check">
            <input
              type="checkbox"
              checked={items.includes(o)}
              onChange={(e) => onChange(e.target.checked ? [...items, o] : items.filter((i) => i !== o))}
            />
            <span>{String(o)}</span>
          </label>
        ))}
        <Help schema={schema} />
      </fieldset>
    );
  }

  const set = (i: number, v: unknown) => onChange(items.map((old, j) => (j === i ? v : old)));
  return (
    <fieldset className="plugin-fieldset">
      <legend>{label}</legend>
      <Help schema={schema} />
      {items.length === 0 && <p className="muted"><Trans>None yet.</Trans></p>}
      {items.map((item, i) => (
        <div key={i} className="plugin-array-item">
          <div className="plugin-array-body">
            <Field
              name={`item${i + 1}`}
              schema={{ ...itemSchema, title: `${itemSchema.title ?? label} #${i + 1}` }}
              value={item}
              required
              onChange={(v) => set(i, v)}
            />
          </div>
          <button type="button" className="link" onClick={() => onChange(items.filter((_, j) => j !== i))}>
            <Trans>Remove</Trans>
          </button>
        </div>
      ))}
      <div className="actions start">
        <button type="button" disabled={full} onClick={() => onChange([...items, emptyValue(itemSchema)])}>
          <Trans>Add</Trans>
        </button>
        {full && <small className="muted"><Trans>At most {ph({ maxItems: schema.maxItems ?? 0 })}.</Trans></small>}
      </div>
    </fieldset>
  );
}

function ObjectFields({
  schema,
  value,
  onChange,
  secret,
}: {
  schema: JsonSchema;
  value: Values;
  onChange: (v: Values) => void;
  /** Draws the secrets of a form's top level, whose values aren't among `value`. */
  secret?: (name: string, schema: JsonSchema) => ReactNode;
}) {
  const required = new Set(schema.required ?? []);
  return (
    <>
      {Object.entries(schema.properties ?? {}).map(
        ([k, sub]) =>
          secret?.(k, sub) ??
          (sub.writeOnly ? (
            <ListSecret key={k} name={k} schema={sub} value={value[k]} onChange={(v) => onChange({ ...value, [k]: v })} />
          ) : (
            <Field
              key={k}
              name={k}
              schema={sub}
              value={value[k]}
              required={required.has(k)}
              onChange={(v) => onChange({ ...value, [k]: v })}
            />
          )),
      )}
    </>
  );
}

/** A secret of one item of a list. */
function ListSecret({ value, onChange, ...field }: Omit<FieldProps, "required">) {
  const saved = isSavedSecret(value);
  const edit: SecretEdit = saved
    ? (value.edit ?? { kind: "keep" })
    : typeof value === "string" && value !== ""
      ? { kind: "set", value }
      : { kind: "keep" };
  return <SecretField {...field} isSet={saved} edit={edit} onEdit={(e) => onChange(editListSecret(value, e))} />;
}

function SecretField({
  name,
  schema,
  isSet,
  edit,
  onEdit,
}: {
  name: string;
  schema: JsonSchema;
  isSet: boolean;
  edit: SecretEdit;
  onEdit: (e: SecretEdit) => void;
}) {
  const id = useId();
  // A generated value is shown (so it can be copied) until it's saved; then never again.
  const [generated, setGenerated] = useState<string | null>(null);
  const shown = generated !== null && edit.kind === "set" && edit.value === generated;
  const state =
    edit.kind === "clear" ? t`will be cleared` : edit.kind === "set" ? t`will be replaced` : isSet ? t`set` : t`not set`;
  return (
    <label className="field" htmlFor={id}>
      <span>
        {labelFor(name, schema)} <small className="muted"><Trans>(secret, {state})</Trans></small>
      </span>
      <div className="field-row">
        <input
          id={id}
          type={shown ? "text" : "password"}
          readOnly={shown}
          autoComplete="new-password"
          placeholder={isSet ? t`Leave empty to keep the current value` : ""}
          value={edit.kind === "set" ? edit.value : ""}
          onChange={(e) => onEdit(e.target.value ? { kind: "set", value: e.target.value } : { kind: "keep" })}
        />
        {schema.format === "token" && (
          <button
            type="button"
            onClick={() => {
              const value = generateToken();
              setGenerated(value);
              onEdit({ kind: "set", value });
            }}
          >
            <Trans>Generate</Trans>
          </button>
        )}
        {shown && (
          <button type="button" onClick={() => void navigator.clipboard?.writeText(generated)}>
            <Trans>Copy</Trans>
          </button>
        )}
        {isSet && (
          <button type="button" onClick={() => onEdit({ kind: "clear" })}>
            <Trans context="remove a stored value">Clear</Trans>
          </button>
        )}
      </div>
      {shown && <small className="muted"><Trans>Copy it now: once saved, it isn't shown again.</Trans></small>}
      <Help schema={schema} />
    </label>
  );
}

export function SchemaForm({
  schema,
  values,
  onChange,
  secrets,
  secretsSet,
  onSecret,
}: {
  schema: JsonSchema;
  values: Values;
  onChange: (v: Values) => void;
  secrets: Record<string, SecretEdit>;
  secretsSet: string[];
  onSecret: (name: string, edit: SecretEdit) => void;
}) {
  const secret = (k: string, sub: JsonSchema) => {
    const edit = secrets[k];
    return edit && <SecretField key={k} name={k} schema={sub} isSet={secretsSet.includes(k)} edit={edit} onEdit={(e) => onSecret(k, e)} />;
  };
  return (
    <div className="plugin-form">
      <ObjectFields schema={schema} value={values} onChange={onChange} secret={secret} />
    </div>
  );
}
