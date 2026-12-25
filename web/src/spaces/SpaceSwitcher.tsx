// The header's space switcher. Hidden while the caller has a single space, so an install
// with one space looks as it did before spaces. Switching loads the other space's pages
// (`/s/<slug>/`): its torrents, sync socket and settings are all different.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";

import type { PatchSpaceRequest } from "../api/generated/PatchSpaceRequest";
import type { SpaceContext } from "../api/generated/SpaceContext";
import type { SpaceView } from "../api/generated/SpaceView";
import { describeError } from "../auth/flow";
import { useCapability } from "../components/capabilities";
import { ContextMenu } from "../components/ContextMenu";
import type { Point } from "../components/contextMenuModel";
import { IconCheck, IconChevronDown, IconSearch, IconSettings } from "../components/Icons";
import { copyText, showToast } from "../components/Toast";
import { Tooltip } from "../components/Tooltip";
import { formatRate } from "../format";
import { navigate } from "../router";
import { spacesApi } from "./api";
import { applySpaceUpdate, refreshSpaces, useSpaceContext } from "./context";
import { spaceHome, withPrefix } from "./prefix";
import { buildSpaceMenuEntries, buildSpaceMenuHeader, type SpaceQuickEditField } from "./spaceMenuModel";
import { SpaceQuickEditDialog } from "./SpaceQuickEditDialog";
import {
  filterSpaces,
  formatTorrentCount,
  spaceActivity,
  spaceInitials,
  spaceTone,
  summarizeSpaces,
} from "./spaceSwitcherModel";
import "./spaceSwitcher.css";

/** Show the quick filter box once there are enough spaces to scan. */
const FILTER_THRESHOLD = 5;

export function SpaceSwitcher() {
  const ctx = useSpaceContext();
  if (!ctx || ctx.spaces.length < 2) return null;
  return <SpaceSwitcherControl ctx={ctx} />;
}

interface ControlProps {
  ctx: SpaceContext;
  /** Test hook: render the popover open on initial mount. */
  initialOpen?: boolean;
  /** Override navigation (for tests). */
  onSwitch?: (slug: string) => void;
  /** Override opening the Spaces management page (for tests). */
  onManage?: () => void;
  /** Override patching a space's display fields (for tests). */
  onPatch?: (slug: string, patch: PatchSpaceRequest) => Promise<SpaceView>;
}

export function SpaceSwitcherControl({
  ctx,
  initialOpen = false,
  onSwitch = (slug) => location.assign(spaceHome(slug)),
  onManage = () => navigate("/spaces"),
  onPatch = (slug, patch) => spacesApi.patch(slug, patch),
}: ControlProps) {
  const [open, setOpen] = useState(initialOpen);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [menu, setMenu] = useState<{ spaceId: number; anchor: Point } | null>(null);
  const [editing, setEditing] = useState<{ spaceId: number; focus: SpaceQuickEditField } | null>(null);

  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const optionRefs = useRef<Array<HTMLAnchorElement | null>>([]);
  const hasOverlayRef = useRef(false);
  hasOverlayRef.current = menu !== null || editing !== null;
  const menuId = useId();

  const hasBadges = useCapability("space-badges");
  const showFilter = ctx.spaces.length >= FILTER_THRESHOLD;
  const filtered = useMemo(() => filterSpaces(ctx.spaces, query), [ctx.spaces, query]);
  const summary = useMemo(() => summarizeSpaces(ctx.spaces, ctx.current.slug), [ctx.spaces, ctx.current.slug]);
  const canManage = ctx.serverAdmin || ctx.spaces.some((s) => s.role === "admin");

  // Keep the highlighted index in bounds when filtering.
  const clampedActive = filtered.length === 0 ? -1 : Math.min(activeIndex, filtered.length - 1);

  // Refresh live per-space counts and rates while the picker is open.
  useEffect(() => {
    if (!open) return;
    void refreshSpaces();
    const timer = setInterval(() => void refreshSpaces(), 3_000);
    return () => clearInterval(timer);
  }, [open]);

  // Close on outside click or Escape.
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Element | null;
      if (target?.closest(".ctx-menu, .space-quick-edit-dialog")) return;
      if (rootRef.current && !rootRef.current.contains(target)) {
        setOpen(false);
        setMenu(null);
      }
    };
    const onKeyDown = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
        if (hasOverlayRef.current) return;
        // Close the picker, not whatever Escape would otherwise do (like clearing selection).
        e.stopPropagation();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  // Focus the filter input (if shown) or the current space item on open.
  useEffect(() => {
    if (!open) return;
    const idx = ctx.spaces.findIndex((s) => s.slug === ctx.current.slug);
    const startIdx = idx >= 0 ? idx : 0;
    setActiveIndex(startIdx);
    if (showFilter) {
      searchRef.current?.focus();
    } else {
      optionRefs.current[startIdx]?.focus();
    }
    // Only run on open transition.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  function toggle() {
    setOpen((was) => {
      if (was) return false;
      setQuery("");
      return true;
    });
  }

  function selectSpace(space: SpaceView) {
    setMenu(null);
    setOpen(false);
    if (space.slug === ctx.current.slug) {
      triggerRef.current?.focus();
      return;
    }
    onSwitch(space.slug);
  }

  function openSpaceContextMenu(e: MouseEvent, space: SpaceView) {
    if (e.shiftKey) return;
    e.preventDefault();
    e.stopPropagation();
    setMenu({ spaceId: space.id, anchor: { x: e.clientX, y: e.clientY } });
  }

  async function saveSpacePatch(slug: string, patch: PatchSpaceRequest) {
    const updated = await onPatch(slug, patch);
    applySpaceUpdate(updated);
    showToast(t`Saved ${{ name: updated.name }}`, "ok");
  }

  async function setSpaceColor(space: SpaceView, color: string) {
    if ((space.color ?? "") === color) return;
    try {
      await saveSpacePatch(space.slug, { color });
    } catch (err) {
      const problem = describeError(err);
      if (problem) showToast(problem, "err");
    }
  }

  function handleOptionClick(e: MouseEvent<HTMLAnchorElement>, space: SpaceView) {
    // Allow modifier clicks (Ctrl/Cmd/Shift/Alt) or non-primary buttons to open in a new tab naturally.
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) {
      setOpen(false);
      return;
    }
    e.preventDefault();
    selectSpace(space);
  }

  function handleMenuKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    if (filtered.length === 0) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      const next = (clampedActive + 1) % filtered.length;
      setActiveIndex(next);
      if (!showFilter) optionRefs.current[next]?.focus();
      else optionRefs.current[next]?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      const prev = (clampedActive - 1 + filtered.length) % filtered.length;
      setActiveIndex(prev);
      if (!showFilter) optionRefs.current[prev]?.focus();
      else optionRefs.current[prev]?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Home") {
      e.preventDefault();
      setActiveIndex(0);
      if (!showFilter) optionRefs.current[0]?.focus();
      else optionRefs.current[0]?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "End") {
      e.preventDefault();
      const last = filtered.length - 1;
      setActiveIndex(last);
      if (!showFilter) optionRefs.current[last]?.focus();
      else optionRefs.current[last]?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter" && showFilter && document.activeElement === searchRef.current) {
      e.preventDefault();
      const target = filtered[clampedActive];
      if (target) selectSpace(target);
    } else if (e.key === " " && document.activeElement !== searchRef.current) {
      const target = filtered[clampedActive];
      if (target && optionRefs.current[clampedActive] === document.activeElement) {
        e.preventDefault();
        selectSpace(target);
      }
    }
  }

  const currentTone = spaceTone(ctx.current.slug, ctx.current.color);
  const currentInitials = spaceInitials(ctx.current.name, ctx.current.slug, ctx.current.icon);
  const menuSpace = menu ? ctx.spaces.find((s) => s.id === menu.spaceId) ?? null : null;
  const editingSpace = editing ? ctx.spaces.find((s) => s.id === editing.spaceId) ?? null : null;
  const triggerTooltipDetail = [
    ctx.current.description || null,
    summary.otherErrors > 0
      ? t`${plural({ otherErrors: summary.otherErrors }, { one: "# error", other: "# errors" })} in other spaces`
      : null,
  ]
    .filter(Boolean)
    .join(" · ");

  const manageHref = typeof location === "undefined" ? "/spaces" : withPrefix(location.pathname, "/spaces");

  return (
    <div className="space-switcher" ref={rootRef}>
      <Tooltip
        label={t`Space: ${{ name: ctx.current.name }} (${{ slug: ctx.current.slug }})`}
        detail={triggerTooltipDetail || undefined}
        disabled={open}
      >
        <button
          ref={triggerRef}
          type="button"
          className={`space-switcher-trigger ${open ? "is-open" : ""}`}
          aria-label={t`Space: ${{ name: ctx.current.name }}`}
          aria-haspopup="dialog"
          aria-expanded={open}
          aria-controls={open ? menuId : undefined}
          onClick={toggle}
          onContextMenu={(e) => openSpaceContextMenu(e, ctx.current)}
        >
          <span className={`space-avatar space-avatar-sm space-tone-${currentTone}`} aria-hidden="true">
            {currentInitials}
          </span>
          <span className="space-switcher-name" dir="auto">{ctx.current.name}</span>
          {summary.otherErrors > 0 && (
            <span
              className="space-switcher-alert-dot"
              aria-label={plural({ otherErrors: summary.otherErrors }, { one: "# error in other spaces", other: "# errors in other spaces" })}
            />
          )}
          <IconChevronDown size={14} className="space-switcher-chevron" />
        </button>
      </Tooltip>

      {open && (
        <div
          id={menuId}
          className="space-switcher-menu"
          role="dialog"
          aria-label={t`Switch space`}
          onKeyDown={handleMenuKeyDown}
        >
          <div className="space-switcher-header">
            <span className="space-switcher-title">
              <Trans>
                Spaces
                <span className="space-switcher-count">{ph({ spacesCount: ctx.spaces.length })}</span>
              </Trans>
            </span>
            {summary.hasStats && (
              <span className="space-switcher-totals">
                <span>{formatTorrentCount(summary.torrents)}</span>
                {summary.downloadRate > 0 && (
                  <span className="spark-down-text">↓ {formatRate(summary.downloadRate)}</span>
                )}
                {summary.uploadRate > 0 && (
                  <span className="spark-up-text">↑ {formatRate(summary.uploadRate)}</span>
                )}
              </span>
            )}
          </div>

          {showFilter && (
            <div className="space-switcher-search">
              <IconSearch size={14} className="space-switcher-search-icon" />
              <input
                ref={searchRef}
                type="search"
                value={query}
                placeholder={t`Filter spaces…`}
                aria-label={t`Filter spaces`}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setActiveIndex(0);
                }}
              />
            </div>
          )}

          <div className="space-switcher-list" role="listbox" aria-label={t`Available spaces`}>
            {filtered.length === 0 ? (
              <div className="space-switcher-empty muted"><Trans>No spaces match &ldquo;{ph({ query: query.trim() })}&rdquo;.</Trans></div>
            ) : (
              filtered.map((s, idx) => {
                const isCurrent = s.slug === ctx.current.slug;
                const isActive = idx === clampedActive;
                const tone = spaceTone(s.slug, s.color);
                const activity = spaceActivity(s.stats);
                const st = s.stats;
                const hasRates = st && (st.downloadRate > 0 || st.uploadRate > 0);
                const showRole =
                  s.role === "viewer"
                    ? { label: t`Read only`, cls: "space-role-viewer" }
                    : s.role === "admin" && !ctx.serverAdmin
                      ? { label: t`Admin`, cls: "space-role-admin" }
                      : null;

                return (
                  <a
                    key={s.id}
                    ref={(el) => {
                      optionRefs.current[idx] = el;
                    }}
                    href={spaceHome(s.slug)}
                    role="option"
                    aria-selected={isCurrent}
                    className={`space-option ${isCurrent ? "space-option-current" : ""} ${isActive ? "space-option-active" : ""}`}
                    onMouseEnter={() => setActiveIndex(idx)}
                    onClick={(e) => handleOptionClick(e, s)}
                    onContextMenu={(e) => openSpaceContextMenu(e, s)}
                  >
                    <span className={`space-avatar space-tone-${tone}`} aria-hidden="true">
                      {spaceInitials(s.name, s.slug, s.icon)}
                      {activity !== "idle" && (
                        <span className={`space-activity-dot space-activity-${activity}`} />
                      )}
                    </span>

                    <span className="space-option-body">
                      <span className="space-option-top">
                        <span className="space-option-name" dir="auto">{s.name}</span>
                        <code className="space-option-slug">{s.slug}</code>
                        {showRole && <span className={`space-role ${showRole.cls}`}>{showRole.label}</span>}
                      </span>

                      {s.description && (
                        <span className="space-option-desc" title={s.description}>
                          {s.description}
                        </span>
                      )}

                      {st && (
                        <span className="space-option-meta">
                          <span className="space-option-counts">
                            <span>{formatTorrentCount(st.torrents)}</span>
                            {st.downloading > 0 && (
                              <span className="space-stat-down"><Trans>{ph({ count: st.downloading })} downloading</Trans></span>
                            )}
                            {st.downloading === 0 && st.seeding > 0 && (
                              <span className="space-stat-seed"><Trans>{ph({ count: st.seeding })} seeding</Trans></span>
                            )}
                            {st.errors > 0 && (
                              <span className="space-stat-err">
                                {plural({ errors: st.errors }, { one: "# error", other: "# errors" })}
                              </span>
                            )}
                          </span>
                          {hasRates && (
                            <span className="space-option-rates">
                              {st.downloadRate > 0 && (
                                <span className="spark-down-text">↓ {formatRate(st.downloadRate)}</span>
                              )}
                              {st.uploadRate > 0 && (
                                <span className="spark-up-text">↑ {formatRate(st.uploadRate)}</span>
                              )}
                            </span>
                          )}
                        </span>
                      )}
                    </span>

                    <span className="space-option-check" aria-hidden="true">
                      {isCurrent && <IconCheck size={15} />}
                    </span>
                  </a>
                );
              })
            )}
          </div>

          {canManage && (
            <div className="space-switcher-footer">
              <a
                href={manageHref}
                className="space-switcher-manage"
                onClick={(e) => {
                  if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) {
                    setOpen(false);
                    return;
                  }
                  e.preventDefault();
                  setOpen(false);
                  onManage();
                }}
              >
                <IconSettings size={14} />
                <span><Trans>Manage spaces</Trans></span>
              </a>
            </div>
          )}
        </div>
      )}

      {menu && menuSpace && (
        <ContextMenu
          anchor={menu.anchor}
          ariaLabel={t`Actions for ${{ name: menuSpace.name }}`}
          header={buildSpaceMenuHeader(menuSpace)}
          entries={buildSpaceMenuEntries(menuSpace, {
            isCurrent: menuSpace.slug === ctx.current.slug,
            serverAdmin: ctx.serverAdmin,
            hasBadges,
            onEdit: (space, focus) => setEditing({ spaceId: space.id, focus }),
            onSetColor: (space, color) => void setSpaceColor(space, color),
            onSwitch: (space) => selectSpace(space),
            onOpenNewTab: (space) => {
              setOpen(false);
              window.open(spaceHome(space.slug), "_blank", "noopener");
            },
            onCopyLink: (space) => {
              const url =
                typeof location === "undefined"
                  ? spaceHome(space.slug)
                  : new URL(spaceHome(space.slug), location.origin).href;
              void copyText(url, t`link`);
            },
            onManage: () => {
              setOpen(false);
              onManage();
            },
          })}
          onClose={() => setMenu(null)}
        />
      )}

      {editing && editingSpace && (
        <SpaceQuickEditDialog
          space={editingSpace}
          initialFocus={editing.focus}
          onSave={saveSpacePatch}
          onClose={() => setEditing(null)}
        />
      )}
    </div>
  );
}
