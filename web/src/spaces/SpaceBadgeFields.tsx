import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import type { RefObject } from "react";

import { said } from "../i18n/said";
import { Tooltip } from "../components/Tooltip";
import { spaceColors, spaceInitials, spaceTone, validateSpaceIcon } from "./spaceSwitcherModel";

interface Props {
  name: string;
  slug: string;
  icon: string;
  color: string;
  disabled?: boolean;
  iconRef?: RefObject<HTMLInputElement | null>;
  onIcon: (icon: string) => void;
  onColor: (color: string) => void;
}

/** A space's badge: its letters or emoji, and its color. Empty ones are chosen for it. */
export function SpaceBadgeFields({ name, slug, icon, color, disabled = false, iconRef, onIcon, onColor }: Props) {
  const problem = validateSpaceIcon(icon);
  return (
    <div className="space-badge-fields">
      <label className="field">
        <span><Trans>Icon</Trans></span>
        <input
          ref={iconRef}
          type="text"
          className="space-icon-input"
          value={icon}
          placeholder={spaceInitials(name, slug)}
          autoComplete="off"
          aria-invalid={problem !== null}
          disabled={disabled}
          onChange={(e) => onIcon(e.target.value)}
        />
        {problem ? (
          <small className="error-text" role="alert">{said(problem)}</small>
        ) : (
          <small className="muted">
            <Trans>1 or 2 characters, or an emoji. Leave empty to use the name’s initials.</Trans>
          </small>
        )}
      </label>
      <div className="field">
        <span><Trans>Badge color</Trans></span>
        <div className="space-color-picker" role="group" aria-label={t`Badge color`}>
          <button
            type="button"
            className={`space-color-swatch space-color-swatch-auto space-tone-${spaceTone(slug)} ${color === "" ? "is-selected" : ""}`}
            aria-pressed={color === ""}
            disabled={disabled}
            onClick={() => onColor("")}
          >
            <Trans>Automatic</Trans>
          </button>
          {spaceColors().map((c) => (
            <Tooltip key={c.id} label={c.label}>
              <button
                type="button"
                className={`space-color-swatch space-tone-${c.tone} ${color === c.id ? "is-selected" : ""}`}
                aria-label={c.label}
                aria-pressed={color === c.id}
                disabled={disabled}
                onClick={() => onColor(c.id)}
              />
            </Tooltip>
          ))}
        </div>
      </div>
    </div>
  );
}
