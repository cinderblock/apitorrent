// The desktop toolbar's server switcher. Mirrors SpaceSwitcher: a compact trigger with a
// rich popover to switch between saved servers, and a "Manage servers" footer link to the
// full-page Servers view (/servers) instead of a modal dialog.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";

import { said } from "../i18n/said";
import type { ConnectionStatus } from "../api/sync";
import { IconCheck, IconChevronDown, IconComputer, IconSearch, IconServer, IconSettings } from "../components/Icons";
import { Tooltip } from "../components/Tooltip";
import { navigate } from "../router";
import { withPrefix } from "../spaces/prefix";
import { useDesktopTarget, type DesktopTarget } from "../windowTitle";
import { desktop, type DesktopState, type ProfileView } from "./bridge";
import {
  connectionStatusLabel,
  filterServers,
  serverActivity,
  serverHost,
  serverMetaParts,
  serverTone,
} from "./serverSwitcherModel";
import { describe } from "./util";
import "../spaces/spaceSwitcher.css";

/** Show the quick filter box once there are enough servers to scan (matches SpaceSwitcher). */
const FILTER_THRESHOLD = 5;

export function ServerSwitcher({
  status,
  loadingLabel,
}: {
  status?: ConnectionStatus;
  loadingLabel?: string | null;
}) {
  const target = useDesktopTarget();
  const [state, setState] = useState<DesktopState | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  const load = useCallback(() => {
    desktop.state().then(
      (s) => {
        setState(s);
        setLoadError(null);
      },
      (e: unknown) => setLoadError(describe(e)),
    );
  }, []);

  return (
    <ServerSwitcherControl
      target={target}
      state={state}
      loadError={loadError}
      status={status}
      loadingLabel={loadingLabel}
      onOpen={load}
      onSwitch={async (id) => {
        await desktop.activate(id);
        location.assign("/");
      }}
      onManage={() => navigate("/servers")}
    />
  );
}

interface ControlProps {
  target: DesktopTarget | null;
  state: DesktopState | null;
  loadError?: string | null;
  status?: ConnectionStatus;
  loadingLabel?: string | null;
  /** Test hook: render the popover open on initial mount. */
  initialOpen?: boolean;
  /** Called each time the popover opens so the profile list stays current. */
  onOpen?: () => void;
  /** Switch to another saved server profile. */
  onSwitch: (id: string) => Promise<void>;
  /** Open the full-page Servers management view. */
  onManage?: () => void;
}

export function ServerSwitcherControl({
  target,
  state,
  loadError = null,
  status,
  loadingLabel,
  initialOpen = false,
  onOpen,
  onSwitch,
  onManage = () => navigate("/servers"),
}: ControlProps) {
  const [open, setOpen] = useState(initialOpen);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [switchError, setSwitchError] = useState<string | null>(null);

  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const optionRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const menuId = useId();

  const profiles = state?.profiles ?? [];
  const currentId = state?.connection?.profileId ?? target?.id ?? null;
  const activeProfile = profiles.find((p) => p.id === currentId) ?? null;

  const showFilter = profiles.length >= FILTER_THRESHOLD;
  const filtered = useMemo(() => filterServers(profiles, query), [profiles, query]);
  const clampedActive = filtered.length === 0 ? -1 : Math.min(activeIndex, filtered.length - 1);

  // Refresh the saved profiles whenever the popover opens.
  useEffect(() => {
    if (!open) return;
    onOpen?.();
  }, [open, onOpen]);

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

  // Focus the filter input (if shown) or the current server item on open.
  useEffect(() => {
    if (!open) return;
    const idx = profiles.findIndex((p) => p.id === currentId);
    const startIdx = idx >= 0 ? idx : 0;
    setActiveIndex(startIdx);
    if (showFilter) {
      searchRef.current?.focus();
    } else {
      optionRefs.current[startIdx]?.focus();
    }
    // Only run when the popover opens or finishes its initial load.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, profiles.length > 0]);

  function toggle() {
    setOpen((was) => {
      if (was) return false;
      setQuery("");
      setSwitchError(null);
      return true;
    });
  }

  async function selectServer(profile: ProfileView) {
    if (busyId !== null) return;
    if (profile.id === currentId) {
      setOpen(false);
      triggerRef.current?.focus();
      return;
    }
    setBusyId(profile.id);
    setSwitchError(null);
    try {
      await onSwitch(profile.id);
    } catch (e) {
      setSwitchError(describe(e));
      setBusyId(null);
    }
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
      const chosen = filtered[clampedActive];
      if (chosen) void selectServer(chosen);
    }
  }

  const label = activeProfile?.name ?? target?.name ?? t`Servers`;
  const host = activeProfile ? serverHost(activeProfile) : target?.detail;
  const isLocal = activeProfile ? activeProfile.mode === "local" : (target?.local ?? false);
  const triggerTone = activeProfile
    ? serverTone(activeProfile)
    : target
      ? serverTone({ id: target.id, name: target.name, mode: target.local ? "local" : "remote" })
      : 0;
  const triggerDot = status === "live" ? "live" : status === "connecting" || status === "reconnecting" ? "connecting" : null;
  const statusText = connectionStatusLabel(status, loadingLabel);
  const manageHref = typeof location === "undefined" ? "/servers" : withPrefix(location.pathname, "/servers");
  const errorText = switchError ?? loadError ?? state?.connectError ?? null;

  return (
    <div className="space-switcher server-switcher" ref={rootRef}>
      <Tooltip label={host ? `${label} (${host})` : label} detail={statusText || undefined} disabled={open}>
        <button
          ref={triggerRef}
          type="button"
          className={`space-switcher-trigger ${open ? "is-open" : ""}`}
          aria-label={statusText ? t`Server: ${label}, ${statusText}` : t`Server: ${label}`}
          aria-haspopup="dialog"
          aria-expanded={open}
          aria-controls={open ? menuId : undefined}
          onClick={toggle}
        >
          <span className={`space-avatar space-avatar-sm space-tone-${triggerTone}`} aria-hidden="true">
            {isLocal ? <IconComputer size={12} /> : <IconServer size={12} />}
            {triggerDot && <span className={`space-activity-dot space-activity-dot-sm space-activity-${triggerDot}`} />}
          </span>
          <span className="space-switcher-name" dir="auto">{label}</span>
          <IconChevronDown size={14} className="space-switcher-chevron" />
        </button>
      </Tooltip>

      {open && (
        <div
          id={menuId}
          className="space-switcher-menu"
          role="dialog"
          aria-label={t`Switch server`}
          onKeyDown={handleMenuKeyDown}
        >
          <div className="space-switcher-header">
            <span className="space-switcher-title">
              <Trans>Servers</Trans>
              {state && <span className="space-switcher-count">{profiles.length}</span>}
            </span>
            {statusText && (
              <span className="space-switcher-totals">
                <span className={status === "live" ? "space-stat-seed" : "warn-text"}>{statusText}</span>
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
                placeholder={t`Filter servers…`}
                aria-label={t`Filter servers`}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setActiveIndex(0);
                }}
              />
            </div>
          )}

          <div className="space-switcher-list" role="listbox" aria-label={t`Saved servers`}>
            {!state && !loadError ? (
              <div className="space-switcher-empty muted"><Trans>Loading…</Trans></div>
            ) : filtered.length === 0 ? (
              <div className="space-switcher-empty muted">
                {profiles.length === 0 ? t`No servers saved yet.` : t`No servers match “${{ query: query.trim() }}”.`}
              </div>
            ) : (
              filtered.map((p, idx) => {
                const isCurrent = p.id === currentId;
                const isActive = idx === clampedActive;
                const tone = serverTone(p);
                const activity = serverActivity(p, isCurrent, status);
                const host = serverHost(p);
                const meta = serverMetaParts(p);
                const isConnecting = busyId === p.id;

                return (
                  <button
                    key={p.id}
                    ref={(el) => {
                      optionRefs.current[idx] = el;
                    }}
                    type="button"
                    role="option"
                    aria-selected={isCurrent}
                    disabled={busyId !== null}
                    className={`space-option ${isCurrent ? "space-option-current" : ""} ${isActive ? "space-option-active" : ""}`}
                    onMouseEnter={() => setActiveIndex(idx)}
                    onClick={() => void selectServer(p)}
                  >
                    <span className={`space-avatar space-tone-${tone}`} aria-hidden="true">
                      {p.mode === "local" ? <IconComputer size={15} /> : <IconServer size={15} />}
                      {activity !== "idle" && <span className={`space-activity-dot space-activity-${activity}`} />}
                    </span>

                    <span className="space-option-body">
                      <span className="space-option-top">
                        <span className="space-option-name" dir="auto">{p.name}</span>
                        {host ? (
                          <code className="space-option-slug">{host}</code>
                        ) : (
                          <span className="space-role space-role-local"><Trans>Local</Trans></span>
                        )}
                        {p.mode === "remote" && !p.hasToken && (
                          <span className="space-role space-role-error"><Trans>Not signed in</Trans></span>
                        )}
                      </span>

                      {(meta.length > 0 || isConnecting) && (
                        <span className="space-option-meta">
                          <span className="space-option-counts">
                            {isConnecting ? (
                              <span className="space-stat-down"><Trans>Connecting…</Trans></span>
                            ) : (
                              meta.map((part) => <span key={part}>{part}</span>)
                            )}
                          </span>
                        </span>
                      )}
                    </span>

                    <span className="space-option-check" aria-hidden="true">
                      {isCurrent && <IconCheck size={15} />}
                    </span>
                  </button>
                );
              })
            )}
          </div>

          {errorText && (
            <p className="error-text switcher-error" role="alert">
              {said(errorText)}
            </p>
          )}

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
              <span><Trans>Manage servers</Trans></span>
            </a>
          </div>
        </div>
      )}
    </div>
  );
}
