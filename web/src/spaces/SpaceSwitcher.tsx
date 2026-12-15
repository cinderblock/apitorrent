// The header's space switcher. Hidden while the caller has a single space, so an install
// with one space looks as it did before spaces. Switching loads the other space's pages
// (`/s/<slug>/`): its torrents, sync socket and settings are all different.

import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";

import type { SpaceContext } from "../api/generated/SpaceContext";
import type { SpaceView } from "../api/generated/SpaceView";
import { IconCheck, IconChevronDown, IconSearch, IconSettings } from "../components/Icons";
import { formatRate } from "../format";
import { navigate } from "../router";
import { refreshSpaces, useSpaceContext } from "./context";
import { spaceHome, withPrefix } from "./prefix";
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
}

export function SpaceSwitcherControl({
  ctx,
  initialOpen = false,
  onSwitch = (slug) => location.assign(spaceHome(slug)),
  onManage = () => navigate("/spaces"),
}: ControlProps) {
  const [open, setOpen] = useState(initialOpen);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);

  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const optionRefs = useRef<Array<HTMLAnchorElement | null>>([]);
  const menuId = useId();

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
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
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
    setOpen(false);
    if (space.slug === ctx.current.slug) {
      triggerRef.current?.focus();
      return;
    }
    onSwitch(space.slug);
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

  const currentTone = spaceTone(ctx.current.slug);
  const currentInitials = spaceInitials(ctx.current.name, ctx.current.slug);
  const triggerTitleParts = [
    `Space: ${ctx.current.name} (${ctx.current.slug})`,
    ctx.current.description || null,
    summary.otherErrors > 0
      ? `${summary.otherErrors === 1 ? "1 error" : `${summary.otherErrors} errors`} in other spaces`
      : null,
  ].filter(Boolean);

  const manageHref = typeof location === "undefined" ? "/spaces" : withPrefix(location.pathname, "/spaces");

  return (
    <div className="space-switcher" ref={rootRef}>
      <button
        ref={triggerRef}
        type="button"
        className={`space-switcher-trigger ${open ? "is-open" : ""}`}
        aria-label={`Space: ${ctx.current.name}`}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        title={triggerTitleParts.join(" — ")}
        onClick={toggle}
      >
        <span className={`space-avatar space-avatar-sm space-tone-${currentTone}`} aria-hidden="true">
          {currentInitials}
        </span>
        <span className="space-switcher-name">{ctx.current.name}</span>
        {summary.otherErrors > 0 && (
          <span
            className="space-switcher-alert-dot"
            aria-label={`${summary.otherErrors} errors in other spaces`}
          />
        )}
        <IconChevronDown size={14} className="space-switcher-chevron" />
      </button>

      {open && (
        <div
          id={menuId}
          className="space-switcher-menu"
          role="dialog"
          aria-label="Switch space"
          onKeyDown={handleMenuKeyDown}
        >
          <div className="space-switcher-header">
            <span className="space-switcher-title">
              Spaces
              <span className="space-switcher-count">{ctx.spaces.length}</span>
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
                placeholder="Filter spaces…"
                aria-label="Filter spaces"
                onChange={(e) => {
                  setQuery(e.target.value);
                  setActiveIndex(0);
                }}
              />
            </div>
          )}

          <div className="space-switcher-list" role="listbox" aria-label="Available spaces">
            {filtered.length === 0 ? (
              <div className="space-switcher-empty muted">No spaces match &ldquo;{query.trim()}&rdquo;.</div>
            ) : (
              filtered.map((s, idx) => {
                const isCurrent = s.slug === ctx.current.slug;
                const isActive = idx === clampedActive;
                const tone = spaceTone(s.slug);
                const activity = spaceActivity(s.stats);
                const st = s.stats;
                const hasRates = st && (st.downloadRate > 0 || st.uploadRate > 0);
                const showRole =
                  s.role === "viewer"
                    ? { label: "Read only", cls: "space-role-viewer" }
                    : s.role === "admin" && !ctx.serverAdmin
                      ? { label: "Admin", cls: "space-role-admin" }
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
                  >
                    <span className={`space-avatar space-tone-${tone}`} aria-hidden="true">
                      {spaceInitials(s.name, s.slug)}
                      {activity !== "idle" && (
                        <span className={`space-activity-dot space-activity-${activity}`} />
                      )}
                    </span>

                    <span className="space-option-body">
                      <span className="space-option-top">
                        <span className="space-option-name">{s.name}</span>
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
                              <span className="space-stat-down">{st.downloading} downloading</span>
                            )}
                            {st.downloading === 0 && st.seeding > 0 && (
                              <span className="space-stat-seed">{st.seeding} seeding</span>
                            )}
                            {st.errors > 0 && (
                              <span className="space-stat-err">
                                {st.errors === 1 ? "1 error" : `${st.errors} errors`}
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
                <span>Manage spaces</span>
              </a>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
