import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState, type FormEvent } from "react";

import { said } from "../i18n/said";
import type { SavedFilter } from "../api/generated/SavedFilter";
import { describeError } from "../auth/flow";
import { filtersOf, savedFor, type SavedFilters } from "../state/savedFilters";
import type { View } from "../state/torrents";
import { IconBookmark } from "./Icons";

/** The longest name the server takes. */
const MAX_NAME = 100;

/** What is being done to the saved filters, beside the chips. */
export type SavedFilterForm = "save" | "rename" | "delete" | null;

interface Props {
  view: View;
  saved: SavedFilters;
  /** The one picked last, which "Save" offers to replace. */
  picked: number | null;
  onPicked: (id: number | null) => void;
  form: SavedFilterForm;
  onForm: (form: SavedFilterForm) => void;
}

/**
 * At the end of the active filters: save them under a name, or, when they are saved ones,
 * their name, with a way to rename or delete it.
 */
export function SaveFilters({ view, saved, picked, onPicked, form, onForm }: Props) {
  if (saved.list === null) return null;
  const now = savedFor(view, saved.list, picked);

  if (now && form === "rename") {
    return (
      <NameForm
        key={now.id}
        initial={now.name}
        taken={(name) => saved.list?.some((s) => s.name === name && s.id !== now.id) ?? false}
        action={() => t`Rename`}
        onSubmit={async (name) => {
          if (name !== now.name) await saved.change(now.id, { name, filters: now.filters });
          onForm(null);
        }}
        onCancel={() => onForm(null)}
      />
    );
  }
  if (now) {
    return (
      <SavedAs
        key={now.id}
        saved={now}
        deleting={form === "delete"}
        onForm={onForm}
        onDelete={async () => {
          await saved.remove(now.id);
          onPicked(null);
          onForm(null);
        }}
      />
    );
  }
  if (form === "save") {
    const list = saved.list;
    const named = (name: string) => list.find((s) => s.name === name);
    return (
      <NameForm
        initial={list.find((s) => s.id === picked)?.name ?? ""}
        action={(name) => (named(name) ? t`Replace` : t`Save`)}
        onSubmit={async (name) => {
          const req = { name, filters: filtersOf(view) };
          const old = named(name);
          const done = old ? await saved.change(old.id, req) : await saved.create(req);
          onPicked(done.id);
          onForm(null);
        }}
        onCancel={() => onForm(null)}
      />
    );
  }
  return (
    <button type="button" className="link save-filters" onClick={() => onForm("save")}>
      <IconBookmark size={12} />
      <Trans>Save these filters…</Trans>
    </button>
  );
}

function SavedAs({
  saved,
  deleting,
  onForm,
  onDelete,
}: {
  saved: SavedFilter;
  deleting: boolean;
  onForm: (form: SavedFilterForm) => void;
  onDelete: () => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { name } = saved;

  async function remove() {
    setBusy(true);
    setError(null);
    try {
      await onDelete();
    } catch (e) {
      setError(describeError(e));
      setBusy(false);
    }
  }

  return (
    <span className="save-filters">
      <IconBookmark size={12} />
      {deleting ? (
        <>
          <span>
            <Trans>
              Delete <b dir="auto">{name}</b>? The torrents stay.
            </Trans>
          </span>
          <button type="button" className="link" onClick={() => onForm(null)}>
            <Trans>Keep it</Trans>
          </button>
          <button type="button" className="link danger-text" disabled={busy} onClick={() => void remove()}>
            <Trans>Delete</Trans>
          </button>
        </>
      ) : (
        <>
          <span>
            <Trans>
              Saved as <b dir="auto">{name}</b>
            </Trans>
          </span>
          <button type="button" className="link" onClick={() => onForm("rename")}>
            <Trans>Rename…</Trans>
          </button>
          <button type="button" className="link" onClick={() => onForm("delete")}>
            <Trans>Delete…</Trans>
          </button>
        </>
      )}
      {error && <span className="error-text" role="alert">{said(error)}</span>}
    </span>
  );
}

function NameForm({
  initial,
  taken,
  action,
  onSubmit,
  onCancel,
}: {
  initial: string;
  /** Whether a name can't be used; without this, every name can. */
  taken?: (name: string) => boolean;
  /** What the button does with this name. */
  action: (name: string) => string;
  onSubmit: (name: string) => Promise<void>;
  onCancel: () => void;
}) {
  const [value, setValue] = useState(initial);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const name = value.trim();
  const clash = taken?.(name) ?? false;

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!name || clash || busy) return;
    setBusy(true);
    setError(null);
    try {
      await onSubmit(name);
    } catch (err) {
      setError(describeError(err));
      setBusy(false);
    }
  }

  return (
    <form
      className="save-filters"
      onSubmit={(e) => void submit(e)}
      onKeyDown={(e) => {
        if (e.key !== "Escape") return;
        e.stopPropagation();
        onCancel();
      }}
    >
      <IconBookmark size={12} />
      <input
        type="text"
        value={value}
        maxLength={MAX_NAME}
        autoFocus
        autoComplete="off"
        aria-label={t`Name for these filters`}
        placeholder={t`Name`}
        onFocus={(e) => e.target.select()}
        onChange={(e) => setValue(e.target.value)}
      />
      <button type="submit" className="link" disabled={!name || clash || busy}>
        {action(name)}
      </button>
      <button type="button" className="link" onClick={onCancel}>
        <Trans>Cancel</Trans>
      </button>
      {clash && <span className="error-text" role="alert"><Trans>Another saved filter has this name.</Trans></span>}
      {error && <span className="error-text" role="alert">{said(error)}</span>}
    </form>
  );
}
