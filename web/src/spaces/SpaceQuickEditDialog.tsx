import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useId, useRef, useState } from "react";

import { said } from "../i18n/said";
import type { PatchSpaceRequest } from "../api/generated/PatchSpaceRequest";
import type { SpaceView } from "../api/generated/SpaceView";
import { describeError } from "../auth/flow";
import { SpaceBadgeFields } from "./SpaceBadgeFields";
import type { SpaceQuickEditField } from "./spaceMenuModel";
import { spaceInitials, spaceTone, validateSpaceIcon } from "./spaceSwitcherModel";

interface Props {
  space: SpaceView;
  initialFocus?: SpaceQuickEditField;
  onSave: (slug: string, patch: PatchSpaceRequest) => Promise<void>;
  onClose: () => void;
}

/** Edit how a space looks in the switcher: its name, badge, and description. */
export function SpaceQuickEditDialog({ space, initialFocus = "name", onSave, onClose }: Props) {
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  const iconRef = useRef<HTMLInputElement>(null);
  const descRef = useRef<HTMLInputElement>(null);

  const [name, setName] = useState(space.name);
  const [icon, setIcon] = useState(space.icon ?? "");
  const [color, setColor] = useState(space.color ?? "");
  const [description, setDescription] = useState(space.description);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const dlg = dialogRef.current;
    if (dlg && !dlg.open) dlg.showModal();
    const target = { name: nameRef, icon: iconRef, description: descRef }[initialFocus].current;
    target?.focus();
    target?.select();
  }, [initialFocus]);

  const newName = name.trim();
  const shownName = newName || space.name;
  const valid = newName !== "" && validateSpaceIcon(icon) === null;

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (!valid) return;
    // Only what changed, so someone else's edit of the rest stays.
    const patch: PatchSpaceRequest = {};
    if (newName !== space.name) patch.name = newName;
    if (description.trim() !== space.description) patch.description = description.trim();
    if (icon.trim() !== (space.icon ?? "")) patch.icon = icon.trim();
    if (color !== (space.color ?? "")) patch.color = color;
    if (Object.keys(patch).length === 0) {
      onClose();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await onSave(space.slug, patch);
      onClose();
    } catch (err) {
      setError(describeError(err));
      setBusy(false);
    }
  }

  return (
    <dialog
      ref={dialogRef}
      className="dialog space-quick-edit-dialog"
      aria-labelledby={titleId}
      onClose={onClose}
      onCancel={(e) => {
        if (busy) e.preventDefault();
      }}
    >
      <form onSubmit={(e) => void submit(e)}>
        <div className="space-quick-edit-head">
          <span className={`space-avatar space-avatar-lg space-tone-${spaceTone(space.slug, color)}`} aria-hidden="true">
            {spaceInitials(shownName, space.slug, icon)}
          </span>
          <div className="space-quick-edit-title-wrap">
            <h2 id={titleId} dir="auto">{shownName}</h2>
            <code className="space-option-slug">/s/{space.slug}/</code>
          </div>
        </div>

        <label className="field">
          <span><Trans>Name</Trans></span>
          <input ref={nameRef} type="text" required value={name} disabled={busy} onChange={(e) => setName(e.target.value)} />
        </label>
        <SpaceBadgeFields
          name={shownName}
          slug={space.slug}
          icon={icon}
          color={color}
          disabled={busy}
          iconRef={iconRef}
          onIcon={setIcon}
          onColor={setColor}
        />
        <label className="field">
          <span><Trans>Description</Trans></span>
          <input
            ref={descRef}
            type="text"
            value={description}
            placeholder={t`Optional`}
            disabled={busy}
            onChange={(e) => setDescription(e.target.value)}
          />
        </label>

        {error && <p className="error-text" role="alert">{said(error)}</p>}

        <div className="actions">
          <button type="button" disabled={busy} onClick={onClose}>
            <Trans>Cancel</Trans>
          </button>
          <button type="submit" className="primary" disabled={busy || !valid}>
            {busy ? t`Saving…` : t`Save`}
          </button>
        </div>
      </form>
    </dialog>
  );
}
