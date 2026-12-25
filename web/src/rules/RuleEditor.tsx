// Creating or changing a rule, with a dry run of what it would take from the current
// candidates.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState, type FormEvent } from "react";

import { said } from "../i18n/said";
import type { DryRun } from "../api/generated/DryRun";
import type { MatchMode } from "../api/generated/MatchMode";
import type { MetadataMatch } from "../api/generated/MetadataMatch";
import type { RuleSpec } from "../api/generated/RuleSpec";
import type { SeedLimits } from "../api/generated/SeedLimits";
import type { VersionField } from "../api/generated/VersionField";
import type { VersionScheme } from "../api/generated/VersionScheme";
import { describeError } from "../auth/flow";
import { NO_SEED_LIMITS, SeedLimitsFields } from "../components/SeedLimitsFields";
import { TagField } from "../components/TagField";
import { withTags } from "../state/tags";
import { rulesApi } from "./api";
import { MATCH_MODES, SCHEMES, VERDICT_TEXT, lines, orNull, problems, textMatch } from "./ruleForm";

function ModeSelect({ value, onChange, label }: { value: MatchMode; onChange: (m: MatchMode) => void; label: string }) {
  return (
    <select aria-label={label} value={value} onChange={(e) => onChange(e.target.value as MatchMode)}>
      {MATCH_MODES.map((m) => (
        <option key={m.mode} value={m.mode}>
          {m.text}
        </option>
      ))}
    </select>
  );
}

export function RuleEditor({
  id,
  initial,
  sources,
  onSaved,
  onCancel,
}: {
  /** The saved rule's id; null for a new one. */
  id: string | null;
  initial: RuleSpec;
  /** Sources that have offered candidates, to pick from. */
  sources: string[];
  onSaved: () => void;
  onCancel: () => void;
}) {
  const [rule, setRule] = useState<RuleSpec>(initial);
  const [sourcesText, setSourcesText] = useState(initial.match.sources.join("\n"));
  const [titleMode, setTitleMode] = useState<MatchMode>(initial.match.title?.mode ?? "contains");
  const [title, setTitle] = useState(initial.match.title?.pattern ?? "");
  const [excludeMode, setExcludeMode] = useState<MatchMode>(initial.match.excludeTitle?.mode ?? "contains");
  const [exclude, setExclude] = useState(initial.match.excludeTitle?.pattern ?? "");
  const [metadata, setMetadata] = useState<MetadataMatch[]>(initial.match.metadata);
  const [include, setInclude] = useState(initial.files.include.join("\n"));
  const [excludeFiles, setExcludeFiles] = useState(initial.files.exclude.join("\n"));
  const [limits, setLimits] = useState<SeedLimits>(
    initial.superseded.action === "seedLimits" ? initial.superseded.limits : { ...NO_SEED_LIMITS, ratio: 2 },
  );
  const [aliasOn, setAliasOn] = useState(initial.alias !== null);
  const [aliasPath, setAliasPath] = useState(initial.alias?.path ?? "");
  const [aliasFile, setAliasFile] = useState(initial.alias?.file ?? "");
  const [dry, setDry] = useState<DryRun | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  /** The rule as the server takes it. */
  function spec(): RuleSpec {
    return {
      ...rule,
      name: rule.name.trim(),
      match: {
        sources: lines(sourcesText),
        title: textMatch(titleMode, title),
        excludeTitle: textMatch(excludeMode, exclude),
        metadata: metadata.filter((m) => m.field.trim() || m.pattern.trim()),
      },
      label: orNull(rule.label ?? ""),
      savePath: orNull(rule.savePath ?? ""),
      files: { include: lines(include), exclude: lines(excludeFiles) },
      superseded: rule.superseded.action === "seedLimits" ? { action: "seedLimits", limits } : rule.superseded,
      alias: aliasOn ? { path: aliasPath.trim(), file: orNull(aliasFile) } : null,
    };
  }

  async function dryRun() {
    setError(null);
    try {
      setDry(await rulesApi.dryRun(spec(), id));
    } catch (e) {
      setError(describeError(e));
    }
  }

  async function save(e: FormEvent) {
    e.preventDefault();
    const s = spec();
    const wrong = problems(s);
    if (wrong.length) {
      setError(wrong.join(" "));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      if (id) await rulesApi.update(id, s);
      else await rulesApi.create(s);
      onSaved();
    } catch (err) {
      setError(describeError(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="account-section rule-editor" onSubmit={(e) => void save(e)}>
      <h2>{id ? t`Change “${{ name: initial.name }}”` : t`New rule`}</h2>
      <label className="field">
        <span><Trans>Name</Trans></span>
        <input value={rule.name} required maxLength={200} onChange={(e) => setRule({ ...rule, name: e.target.value })} />
      </label>
      <label className="check">
        <input type="checkbox" checked={rule.enabled} onChange={(e) => setRule({ ...rule, enabled: e.target.checked })} />
        <Trans>Enabled</Trans>
      </label>

      <h3><Trans>Which releases</Trans></h3>
      <label className="field">
        <span>
          <Trans>Sources, one per line <span className="muted">(empty: every source)</span></Trans>
        </span>
        <textarea rows={2} value={sourcesText} onChange={(e) => setSourcesText(e.target.value)} />
      </label>
      {sources.length > 0 && (
        <p className="muted rule-hint">
          <Trans>Sources with candidates now:</Trans>{" "}
          {sources.map((s, i) => (
            <span key={s}>
              {i > 0 && ", "}
              <button
                type="button"
                className="link"
                onClick={() => setSourcesText(lines(`${sourcesText}\n${s}`).filter((v, j, a) => a.indexOf(v) === j).join("\n"))}
              >
                {s}
              </button>
            </span>
          ))}
        </p>
      )}
      <div className="field-row rule-match">
        <span className="rule-match-label"><Trans>Title</Trans></span>
        <ModeSelect label={t`How the title is matched`} value={titleMode} onChange={setTitleMode} />
        <input aria-label={t`Title pattern`} placeholder={t`anything`} value={title} onChange={(e) => setTitle(e.target.value)} />
      </div>
      <div className="field-row rule-match">
        <span className="rule-match-label"><Trans>But not if it</Trans></span>
        <ModeSelect label={t`How excluded titles are matched`} value={excludeMode} onChange={setExcludeMode} />
        <input aria-label={t`Excluded title pattern`} placeholder={t`nothing`} value={exclude} onChange={(e) => setExclude(e.target.value)} />
      </div>
      {metadata.map((m, i) => (
        <div className="field-row rule-match" key={i}>
          <input
            aria-label={t`Metadata field`}
            className="rule-field-name"
            placeholder={t`field (flavor)`}
            value={m.field}
            onChange={(e) => setMetadata(metadata.map((x, j) => (j === i ? { ...x, field: e.target.value } : x)))}
          />
          <ModeSelect
            label={t`How the field is matched`}
            value={m.mode}
            onChange={(mode) => setMetadata(metadata.map((x, j) => (j === i ? { ...x, mode } : x)))}
          />
          <input
            aria-label={t`Metadata pattern`}
            value={m.pattern}
            onChange={(e) => setMetadata(metadata.map((x, j) => (j === i ? { ...x, pattern: e.target.value } : x)))}
          />
          <button type="button" aria-label={t`Remove this condition`} onClick={() => setMetadata(metadata.filter((_, j) => j !== i))}>
            ✕
          </button>
        </div>
      ))}
      <button type="button" className="link" onClick={() => setMetadata([...metadata, { field: "", mode: "equals", pattern: "" }])}>
        <Trans>+ Metadata condition</Trans>
      </button>

      <h3><Trans>Which are newest</Trans></h3>
      <p className="muted rule-hint">
        <Trans>
          Releases whose version doesn't read under the chosen scheme are left out (the dry run says why). Feed items
          usually have no version: compare their publication dates, or their titles as text.
        </Trans>
      </p>
      <div className="field-row">
        <label className="field grow">
          <span><Trans>Compare</Trans></span>
          <select
            value={rule.order.field}
            onChange={(e) => setRule({ ...rule, order: { ...rule.order, field: e.target.value as VersionField } })}
          >
            <option value="version"><Trans>the version</Trans></option>
            <option value="title"><Trans>the title</Trans></option>
            <option value="published"><Trans>the publication date</Trans></option>
          </select>
        </label>
        <label className="field grow">
          <span><Trans>As</Trans></span>
          <select
            value={rule.order.scheme}
            onChange={(e) => setRule({ ...rule, order: { ...rule.order, scheme: e.target.value as VersionScheme } })}
          >
            {SCHEMES.map((s) => (
              <option key={s.scheme} value={s.scheme}>
                {s.text}
              </option>
            ))}
          </select>
        </label>
        <label className="field">
          <span>
            <Trans>Keep the latest <span className="muted">(0: all)</span></Trans>
          </span>
          <input
            type="number"
            min={0}
            max={1000}
            value={rule.keepLatest}
            onChange={(e) => setRule({ ...rule, keepLatest: Math.max(0, Math.floor(Number(e.target.value) || 0)) })}
          />
        </label>
      </div>

      <h3><Trans>Where they go</Trans></h3>
      <div className="field-row">
        <label className="field grow">
          <span><Trans>Label</Trans></span>
          <input value={rule.label ?? ""} maxLength={100} onChange={(e) => setRule({ ...rule, label: e.target.value })} />
        </label>
        <label className="field grow">
          <span>
            <Trans>Folder <span className="muted">(absolute, or inside the download directory)</span></Trans>
          </span>
          <input value={rule.savePath ?? ""} onChange={(e) => setRule({ ...rule, savePath: e.target.value })} />
        </label>
      </div>
      <div className="field">
        <span><Trans>Tags</Trans></span>
        <TagField
          tags={rule.tags}
          onAdd={(more) => setRule((r) => ({ ...r, tags: withTags(r.tags, more) }))}
          onRemove={(tag) => setRule((r) => ({ ...r, tags: r.tags.filter((x) => x !== tag) }))}
        />
      </div>
      <label className="check">
        <input type="checkbox" checked={rule.paused} onChange={(e) => setRule({ ...rule, paused: e.target.checked })} />
        <Trans>Add paused</Trans>
      </label>
      <div className="field-row">
        <label className="field grow">
          <span>
            <Trans>Download only files matching, one glob per line <span className="muted">(empty: all; *.iso matches the name in any folder)</span></Trans>
          </span>
          <textarea rows={2} value={include} onChange={(e) => setInclude(e.target.value)} />
        </label>
        <label className="field grow">
          <span><Trans>Except files matching</Trans></span>
          <textarea rows={2} value={excludeFiles} onChange={(e) => setExcludeFiles(e.target.value)} />
        </label>
      </div>

      <h3><Trans>When a newer release replaces one</Trans></h3>
      <label className="field">
        <span><Trans>Older releases</Trans></span>
        <select
          value={rule.superseded.action}
          onChange={(e) => {
            const action = e.target.value as RuleSpec["superseded"]["action"];
            setRule({ ...rule, superseded: action === "seedLimits" ? { action, limits } : { action } });
          }}
        >
          <option value="keepSeeding"><Trans>Keep seeding</Trans></option>
          <option value="stop"><Trans>Pause them</Trans></option>
          <option value="seedLimits"><Trans>Seed until a ratio or a time, then…</Trans></option>
        </select>
      </label>
      {rule.superseded.action === "seedLimits" && <SeedLimitsFields value={limits} onChange={setLimits} idPrefix="rule-superseded" />}
      <div className="field">
        <span>
          <Trans>Leave older releases with any of these tags as they are <span className="muted">(until the tag is removed)</span></Trans>
        </span>
        <TagField
          tags={rule.keepTagged}
          onAdd={(more) => setRule((r) => ({ ...r, keepTagged: withTags(r.keepTagged, more) }))}
          onRemove={(tag) => setRule((r) => ({ ...r, keepTagged: r.keepTagged.filter((x) => x !== tag) }))}
        />
      </div>

      <h3><Trans>Stable “latest” path</Trans></h3>
      <label className="check">
        <input type="checkbox" checked={aliasOn} onChange={(e) => setAliasOn(e.target.checked)} />
        <Trans>Keep a path that always names the newest completed release</Trans>
      </label>
      {aliasOn && (
        <div className="field-row">
          <label className="field grow">
            <span><Trans>Path inside the download directory</Trans></span>
            <input placeholder="library/ubuntu/latest-desktop-amd64.iso" value={aliasPath} onChange={(e) => setAliasPath(e.target.value)} />
          </label>
          <label className="field grow">
            <span>
              <Trans>Which file <span className="muted">(a glob; the largest match; empty: the largest file)</span></Trans>
            </span>
            <input placeholder="*.iso" value={aliasFile} onChange={(e) => setAliasFile(e.target.value)} />
          </label>
        </div>
      )}
      {aliasOn && (
        <p className="muted rule-hint">
          <Trans>
            A hard link to the file (a copy if it's on another drive), replaced in one step when a newer release
            finishes. It stays valid after the old torrent is removed.
          </Trans>
        </p>
      )}

      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      <div className="actions start">
        <button type="submit" className="primary" disabled={busy}>
          {id ? t`Save` : t`Create`}
        </button>
        <button type="button" disabled={busy} onClick={() => void dryRun()}>
          <Trans>Dry run</Trans>
        </button>
        <button type="button" onClick={onCancel}>
          <Trans>Cancel</Trans>
        </button>
      </div>
      {dry && <DryRunTable dry={dry} keep={spec().keepLatest} />}
    </form>
  );
}

function DryRunTable({ dry, keep }: { dry: DryRun; keep: number }) {
  return (
    <div className="dry-run" aria-live="polite">
      <h3><Trans>Dry run</Trans></h3>
      <p className="muted">
        {keep === 0 ? (
          <Trans>
            {ph({ matching: dry.entries.length })} of {ph({ considered: dry.considered })} candidates match; every one is kept.
          </Trans>
        ) : (
          <Trans>
            {ph({ matching: dry.entries.length })} of {ph({ considered: dry.considered })} candidates match; the latest {keep} are kept.
          </Trans>
        )}{" "}
        <Trans>Nothing was changed.</Trans>
      </p>
      {dry.entries.length > 0 && (
        <table className="list">
          <thead>
            <tr>
              <th>#</th>
              <th><Trans>Release</Trans></th>
              <th><Trans>Version</Trans></th>
              <th><Trans>What happens</Trans></th>
            </tr>
          </thead>
          <tbody>
            {dry.entries.map((e) => (
              <tr key={`${e.source}\n${e.candidateId}`} className={`verdict-${e.verdict}`}>
                <td>{e.rank ?? ""}</td>
                <td>
                  {e.title}
                  <div className="muted rule-source">{e.source}</div>
                </td>
                <td>{e.version ?? <span className="muted"><Trans>none</Trans></span>}</td>
                <td>
                  {VERDICT_TEXT[e.verdict]}
                  {e.reason && <div className="muted">{e.reason}</div>}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}
