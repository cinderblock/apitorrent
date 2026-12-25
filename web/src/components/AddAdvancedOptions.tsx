// The advanced options torrents are added with: in the Add dialog, and for a watch folder.

import { t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState, type ReactNode } from "react";

import { said } from "../i18n/said";
import type { UnwantedPolicy } from "../api/generated/UnwantedPolicy";
import { countCustomizedAdvanced, DEFAULT_ADVANCED, type AddAdvancedState } from "./addTorrentModel";
import { FILE_ORDERS, topFolders } from "./fileSettings";
import { IconChevronDown } from "./Icons";
import { MoveCompletedFields } from "./MoveCompletedFields";
import { UnpackFolder } from "./Unpacking";
import { SeedLimitsFields } from "./SeedLimitsFields";
import { BOTH_WARNING, TORRENT_NETWORKS } from "./torrentNetwork";
import "./addTorrent.css";

/** They fold away; the heading says how many are set. */
export function AddAdvancedOptions({
  value: advanced,
  onChange,
  idPrefix,
  initialOpen = false,
  moveNote,
  moveErrors = [],
  unpackError,
}: {
  value: AddAdvancedState;
  onChange: (value: AddAdvancedState) => void;
  idPrefix: string;
  initialOpen?: boolean;
  /** Said under the move destination. */
  moveNote?: ReactNode;
  /** What is wrong with the move destinations. */
  moveErrors?: readonly string[];
  /** Why archives can't be unpacked to the folder given. */
  unpackError?: string | null;
}) {
  const [open, setOpen] = useState(initialOpen);
  const customizedCount = countCustomizedAdvanced(advanced);
  function set<K extends keyof AddAdvancedState>(key: K, v: AddAdvancedState[K]) {
    onChange({ ...advanced, [key]: v });
  }
  return (
    <div className="add-advanced-box">
      <button
        type="button"
        className="add-advanced-toggle"
        aria-expanded={open}
        aria-controls={`${idPrefix}-advanced`}
        onClick={() => setOpen((o) => !o)}
      >
        <IconChevronDown size={15} className="add-advanced-chevron" />
        <span><Trans>Advanced options</Trans></span>
        {customizedCount > 0 && (
          <span className="add-pill add-pill-info"><Trans>{customizedCount} set</Trans></span>
        )}
        <span className="add-advanced-spacer" />
        {customizedCount > 0 && (
          <span
            role="button"
            tabIndex={0}
            className="muted"
            style={{ fontSize: 12 }}
            onClick={(e) => {
              e.stopPropagation();
              onChange(DEFAULT_ADVANCED);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                e.stopPropagation();
                onChange(DEFAULT_ADVANCED);
              }
            }}
          >
            <Trans>Reset</Trans>
          </span>
        )}
      </button>

      {open && (
        <div id={`${idPrefix}-advanced`} className="add-advanced-body">
          <fieldset className="add-adv-group">
            <legend><Trans>Download behavior</Trans></legend>
            <div className="field-row">
              <label className="field grow">
                <span><Trans>File order</Trans></span>
                <select
                  value={advanced.fileOrder}
                  onChange={(e) =>
                    set("fileOrder", e.target.value as AddAdvancedState["fileOrder"])
                  }
                >
                  <option value="follow"><Trans>Follow group / server default</Trans></option>
                  {FILE_ORDERS.map(([by, words]) => (
                    <option key={by} value={by}>
                      {words}
                    </option>
                  ))}
                </select>
              </label>
              <label className="field grow">
                <span><Trans>Deselected files with data</Trans></span>
                <select
                  value={advanced.unwantedPolicy}
                  onChange={(e) =>
                    set("unwantedPolicy", e.target.value as UnwantedPolicy)
                  }
                >
                  <option value="hold"><Trans>Move to held area</Trans></option>
                  <option value="delete"><Trans>Delete</Trans></option>
                </select>
              </label>
            </div>

            <div className="add-adv-checks">
              <label className="check">
                <input
                  type="checkbox"
                  checked={advanced.skipFiles}
                  onChange={(e) => set("skipFiles", e.target.checked)}
                />
                <Trans>Skip files that match the patterns in settings</Trans>
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={advanced.sequential}
                  onChange={(e) => set("sequential", e.target.checked)}
                />
                <Trans>Sequential download</Trans>
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={advanced.firstLast}
                  onChange={(e) => set("firstLast", e.target.checked)}
                />
                <Trans>Prioritize first &amp; last pieces</Trans>
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={advanced.queueTop}
                  onChange={(e) => set("queueTop", e.target.checked)}
                />
                <Trans>Add to top of queue</Trans>
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={advanced.superSeed}
                  onChange={(e) => set("superSeed", e.target.checked)}
                />
                <Trans>Super-seeding (BEP 16)</Trans>
              </label>
            </div>
          </fieldset>

          <fieldset className="add-adv-group">
            <legend><Trans>Top folder</Trans></legend>
            <div className="add-radio-row" role="radiogroup" aria-label={tr`Top folder`}>
              <label className="check">
                <input
                  type="radio"
                  name={`${idPrefix}-top`}
                  checked={advanced.topFolder === "follow"}
                  onChange={() => set("topFolder", "follow")}
                />
                <Trans>Server default</Trans>
              </label>
              {topFolders().map(({ value, label }) => (
                <label key={value} className="check">
                  <input
                    type="radio"
                    name={`${idPrefix}-top`}
                    checked={advanced.topFolder === value}
                    onChange={() => set("topFolder", value)}
                  />
                  {label}
                </label>
              ))}
            </div>
          </fieldset>

          <fieldset className="add-adv-group">
            <legend><Trans>Transfer limits</Trans></legend>
            <div className="add-limits-grid">
              <label className="field">
                <span><Trans>Download (KiB/s)</Trans></span>
                <input
                  type="number"
                  min={0}
                  inputMode="numeric"
                  value={advanced.downloadKib}
                  placeholder={tr`No limit`}
                  onChange={(e) => set("downloadKib", e.target.value)}
                />
              </label>
              <label className="field">
                <span><Trans>Upload (KiB/s)</Trans></span>
                <input
                  type="number"
                  min={0}
                  inputMode="numeric"
                  value={advanced.uploadKib}
                  placeholder={tr`No limit`}
                  onChange={(e) => set("uploadKib", e.target.value)}
                />
              </label>
              <label className="field">
                <span><Trans>Max peers</Trans></span>
                <input
                  type="number"
                  min={1}
                  inputMode="numeric"
                  value={advanced.maxConnections}
                  placeholder={tr`Default`}
                  onChange={(e) => set("maxConnections", e.target.value)}
                />
              </label>
              <label className="field">
                <span><Trans>Upload slots</Trans></span>
                <input
                  type="number"
                  min={1}
                  inputMode="numeric"
                  value={advanced.uploadSlots}
                  placeholder={tr`Default`}
                  onChange={(e) => set("uploadSlots", e.target.value)}
                />
              </label>
            </div>
          </fieldset>

          <fieldset className="add-adv-group">
            <legend><Trans>Network</Trans></legend>
            <div className="add-radio-row" role="radiogroup" aria-label={tr`Network`}>
              <label className="check">
                <input type="radio" name={`${idPrefix}-network`} checked={advanced.network === "follow"} onChange={() => set("network", "follow")} />
                <Trans>As its trackers suggest</Trans>
              </label>
              {TORRENT_NETWORKS.map((n) => (
                <label key={n.value} className="check">
                  <input type="radio" name={`${idPrefix}-network`} checked={advanced.network === n.value} onChange={() => set("network", n.value)} />
                  {n.label}
                </label>
              ))}
            </div>
            <p className={advanced.network === "both" ? "network-warning add-hint" : "muted add-hint"}>
              {advanced.network === "follow"
                ? tr`I2P only if all its trackers are on I2P, or if some are and I2P is turned on in Settings → Network. Otherwise the Internet.`
                : advanced.network === "both"
                  ? BOTH_WARNING
                  : TORRENT_NETWORKS.find((n) => n.value === advanced.network)?.description}
            </p>
          </fieldset>

          <fieldset className="add-adv-group">
            <legend><Trans>Seed limits</Trans></legend>
            <div className="add-radio-row" role="radiogroup" aria-label={tr`Seed limits`}>
              <label className="check">
                <input
                  type="radio"
                  name={`${idPrefix}-seed`}
                  checked={advanced.seedMode === "follow"}
                  onChange={() => set("seedMode", "follow")}
                />
                <Trans>Follow group / server default</Trans>
              </label>
              <label className="check">
                <input
                  type="radio"
                  name={`${idPrefix}-seed`}
                  checked={advanced.seedMode === "custom"}
                  onChange={() => set("seedMode", "custom")}
                />
                <Trans>Custom seed limits</Trans>
              </label>
            </div>
            {advanced.seedMode === "custom" && (
              <SeedLimitsFields
                idPrefix={`${idPrefix}-seed`}
                value={advanced.seedLimits}
                onChange={(v) => set("seedLimits", v)}
              />
            )}
          </fieldset>

          <fieldset className="add-adv-group">
            <legend><Trans>Move when complete</Trans></legend>
            <div className="add-radio-row" role="radiogroup" aria-label={tr`Move when complete`}>
              <label className="check">
                <input
                  type="radio"
                  name={`${idPrefix}-move`}
                  checked={advanced.moveMode === "follow"}
                  onChange={() => set("moveMode", "follow")}
                />
                <Trans>Follow group / server default</Trans>
              </label>
              <label className="check">
                <input
                  type="radio"
                  name={`${idPrefix}-move`}
                  checked={advanced.moveMode === "off"}
                  onChange={() => set("moveMode", "off")}
                />
                <Trans>Don&apos;t move</Trans>
              </label>
              <label className="check">
                <input
                  type="radio"
                  name={`${idPrefix}-move`}
                  checked={advanced.moveMode === "custom"}
                  onChange={() => set("moveMode", "custom")}
                />
                <Trans>Custom destination</Trans>
              </label>
            </div>
            {advanced.moveMode === "custom" && (
              <MoveCompletedFields
                idPrefix={`${idPrefix}-move`}
                value={advanced.moveCompleted}
                onChange={(v) => set("moveCompleted", v)}
                note={moveNote}
              />
            )}
            {moveErrors.map((err) => (
              <p key={err} className="error-text add-hint" role="alert">
                {said(err)}
              </p>
            ))}
          </fieldset>

          <fieldset className="add-adv-group">
            <legend><Trans>Unpack archives</Trans></legend>
            <div className="add-radio-row" role="radiogroup" aria-label={tr`Unpack archives`}>
              {UNPACK_MODES.map(([mode, words]) => (
                <label key={mode} className="check">
                  <input
                    type="radio"
                    name={`${idPrefix}-unpack`}
                    checked={advanced.unpackMode === mode}
                    onChange={() => set("unpackMode", mode)}
                  />
                  {words}
                </label>
              ))}
            </div>
            {advanced.unpackMode === "custom" && (
              <UnpackFolder id={`${idPrefix}-unpack-to`} value={advanced.unpack} onChange={(v) => set("unpack", v)} note={moveNote} />
            )}
            {unpackError && (
              <p className="error-text add-hint" role="alert">
                {said(unpackError)}
              </p>
            )}
          </fieldset>
        </div>
      )}
    </div>
  );
}

const UNPACK_MODES: ReadonlyArray<[AddAdvancedState["unpackMode"], string]> = [
  ["follow", tr`Follow group / server default`],
  ["off", tr`Don't unpack`],
  ["custom", tr`Unpack when it finishes`],
];
