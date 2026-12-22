import { t } from "@lingui/core/macro";

import type { SpaceView } from "../api/generated/SpaceView";
import type { ContextMenuEntry, ContextMenuHeader } from "../components/contextMenuModel";
import { IconCopy, IconEdit, IconExternal, IconSettings } from "../components/Icons";
import { canEditSpace, spaceColors, spaceInitials, spaceTone } from "./spaceSwitcherModel";

export type SpaceQuickEditField = "name" | "icon" | "description";

export interface SpaceMenuActions {
  isCurrent: boolean;
  /** Whether the server can change a space's badge (`space-badges`). */
  hasBadges: boolean;
  serverAdmin: boolean;
  onEdit: (space: SpaceView, focus: SpaceQuickEditField) => void;
  onSetColor: (space: SpaceView, color: string) => void;
  onSwitch: (space: SpaceView) => void;
  onOpenNewTab: (space: SpaceView) => void;
  onCopyLink: (space: SpaceView) => void;
  onManage: () => void;
}

export function buildSpaceMenuHeader(space: SpaceView): ContextMenuHeader {
  return {
    title: space.name,
    subtitle: `/s/${space.slug}/`,
  };
}

/** Build the right-click context menu entries for a space in the spaces switcher. */
export function buildSpaceMenuEntries(space: SpaceView, actions: SpaceMenuActions): ContextMenuEntry[] {
  const entries: ContextMenuEntry[] = [];
  const admin = canEditSpace(space, actions.serverAdmin);

  if (admin && actions.hasBadges) {
    const autoTone = spaceTone(space.slug);
    const currentColor = space.color ?? "";
    const colorItems: ContextMenuEntry[] = [
      {
        kind: "action",
        id: "color-auto",
        label: t`Automatic`,
        checked: currentColor === "",
        icon: <span className={`space-color-dot space-tone-${autoTone}`} />,
        onSelect: () => actions.onSetColor(space, ""),
      },
      { kind: "separator", id: "color-sep" },
      ...spaceColors().map<ContextMenuEntry>((c) => ({
        kind: "action",
        id: `color-${c.id}`,
        label: c.label,
        checked: currentColor === c.id,
        icon: <span className={`space-color-dot space-tone-${c.tone}`} />,
        onSelect: () => actions.onSetColor(space, c.id),
      })),
    ];

    const currentTone = spaceTone(space.slug, space.color);
    const badgeText = spaceInitials(space.name, space.slug, space.icon);

    entries.push(
      {
        kind: "action",
        id: "rename",
        label: t`Rename…`,
        icon: <IconEdit size={14} />,
        onSelect: () => actions.onEdit(space, "name"),
      },
      {
        kind: "action",
        id: "change-icon",
        label: t`Change icon…`,
        icon: <span className={`space-menu-badge space-tone-${currentTone}`}>{badgeText}</span>,
        onSelect: () => actions.onEdit(space, "icon"),
      },
      {
        kind: "submenu",
        id: "badge-color",
        label: t`Badge color`,
        icon: <span className={`space-color-dot space-tone-${currentTone}`} />,
        items: colorItems,
      },
      {
        kind: "action",
        id: "edit-description",
        label: space.description ? t`Edit description…` : t`Add description…`,
        onSelect: () => actions.onEdit(space, "description"),
      },
      { kind: "separator", id: "sep-edit" },
    );
  }

  if (!actions.isCurrent) {
    entries.push({
      kind: "action",
      id: "switch",
      label: t`Switch to this space`,
      onSelect: () => actions.onSwitch(space),
    });
  }

  entries.push(
    {
      kind: "action",
      id: "open-tab",
      label: t`Open in new tab`,
      icon: <IconExternal size={14} />,
      onSelect: () => actions.onOpenNewTab(space),
    },
    {
      kind: "action",
      id: "copy-link",
      label: t`Copy link to this space`,
      icon: <IconCopy size={14} />,
      onSelect: () => actions.onCopyLink(space),
    },
  );

  if (admin) {
    entries.push(
      { kind: "separator", id: "sep-manage" },
      {
        kind: "action",
        id: "manage",
        label: t`Manage spaces…`,
        icon: <IconSettings size={14} />,
        onSelect: () => actions.onManage(),
      },
    );
  }

  return entries;
}
