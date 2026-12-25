// Distribution: channels this instance publishes, and channels it subscribes to on other
// instances. Admin-only on the server.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState, type FormEvent } from "react";

import { said } from "../i18n/said";
import { ApiRequestError } from "../api/client";
import type { ChannelInfo } from "../api/generated/ChannelInfo";
import type { ChannelSelector } from "../api/generated/ChannelSelector";
import type { RuleInfo } from "../api/generated/RuleInfo";
import type { SubscriptionInfo } from "../api/generated/SubscriptionInfo";
import type { SubscriptionTrust } from "../api/generated/SubscriptionTrust";
import { describeError } from "../auth/flow";
import { rulesApi } from "./api";
import { When } from "./When";

export function ChannelsSection({ rules }: { rules: RuleInfo[] }) {
  const [channels, setChannels] = useState<ChannelInfo[] | null>(null);
  const [subs, setSubs] = useState<SubscriptionInfo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [adminOnly, setAdminOnly] = useState(false);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const [c, s] = await Promise.all([rulesApi.channels(), rulesApi.subscriptions()]);
      setChannels(c);
      setSubs(s);
    } catch (e) {
      if (e instanceof ApiRequestError && e.code === "admin_only") setAdminOnly(true);
      else setError(describeError(e));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const act = async (f: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await f();
      await load();
      return true;
    } catch (e) {
      setError(describeError(e));
      return false;
    } finally {
      setBusy(false);
    }
  };

  if (adminOnly) {
    return (
      <section className="account-section">
        <h2><Trans>Distribution</Trans></h2>
        <p className="muted"><Trans>Only an admin can publish channels and subscribe to other servers.</Trans></p>
      </section>
    );
  }

  const key = channels?.[0]?.publisherKey;
  return (
    <>
      <section className="account-section">
        <h2><Trans>Channels this server publishes</Trans></h2>
        <p className="muted">
          <Trans>
            A channel is a signed list of torrents, chosen by a rule, a label, or a tag, that other apitorrent servers can
            subscribe to with an API token (a read-only one is enough). Each change gets a new revision; subscribers
            check the signature against this server's channel key and run their own rules over the list.
          </Trans>
        </p>
        {key && (
          <p>
            <Trans>Channel key, for subscribers to pin: <code className="rule-key">{key}</code></Trans>
          </p>
        )}
        {error && (
          <p className="error-text" role="alert">
            {said(error)}
          </p>
        )}
        {channels?.length === 0 && <p className="muted"><Trans>No channels yet.</Trans></p>}
        {channels && channels.length > 0 && (
          <table className="list">
            <thead>
              <tr>
                <th><Trans>Channel</Trans></th>
                <th><Trans>Publishes</Trans></th>
                <th><Trans>Revision</Trans></th>
                <th><Trans>Feed</Trans></th>
                <th />
              </tr>
            </thead>
            <tbody>
              {channels.map((c) => (
                <tr key={c.id}>
                  <td>
                    <strong dir="auto">{c.channel.name}</strong> <span className="muted">{c.id}</span>
                    {!c.channel.enabled && <span className="badge badge-warn"><Trans>off</Trans></span>}
                    {c.channel.description && <div className="muted">{c.channel.description}</div>}
                  </td>
                  <td>
                    {c.channel.selector.kind === "label"
                      ? t`label ${{ label: c.channel.selector.label }}`
                      : c.channel.selector.kind === "tag"
                        ? t`tag ${{ tag: c.channel.selector.tag }}`
                        : t`rule “${{ name: rules.find((r) => c.channel.selector.kind === "rule" && r.id === c.channel.selector.ruleId)?.rule.name ?? "?" }}”`}
                    <div className="muted">
                      {plural({ torrents: c.entries }, { one: "# torrent", other: "# torrents" })}, {c.channel.includeMetainfo ? t`with .torrent files` : t`magnet links only`}
                    </div>
                  </td>
                  <td>
                    {c.revision}
                    <div className="muted">
                      <When ms={c.updatedAt} />
                    </div>
                  </td>
                  <td>
                    <code>/api/v1/channels/{c.id}/feed</code>
                  </td>
                  <td>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void act(() => rulesApi.updateChannel(c.id, { ...c.channel, enabled: !c.channel.enabled }))}
                    >
                      {c.channel.enabled ? t`Stop publishing` : t`Publish`}
                    </button>{" "}
                    <button type="button" className="danger" disabled={busy} onClick={() => void act(() => rulesApi.removeChannel(c.id))}>
                      <Trans>Delete</Trans>
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        <NewChannel rules={rules} busy={busy} act={act} />
      </section>
      <section className="account-section">
        <h2><Trans>Channels this server follows</Trans></h2>
        <p className="muted">
          <Trans>
            Entries from a subscribed channel become candidates from <code>channel:&lt;id&gt;</code>; your rules decide
            which to take. TLS is always verified: trust the publisher's certificate through this computer, a private
            CA, or its pairing code (pinned).
          </Trans>
        </p>
        {subs?.length === 0 && <p className="muted"><Trans>No subscriptions yet.</Trans></p>}
        {subs && subs.length > 0 && (
          <table className="list">
            <thead>
              <tr>
                <th><Trans>Subscription</Trans></th>
                <th><Trans>Revision</Trans></th>
                <th><Trans>Last checked</Trans></th>
                <th />
              </tr>
            </thead>
            <tbody>
              {subs.map((s) => (
                <tr key={s.id}>
                  <td>
                    <strong dir="auto">{s.name}</strong> <span className="muted">channel:{s.id}</span>
                    {!s.enabled && <span className="badge badge-warn"><Trans>off</Trans></span>}
                    <div className="muted">
                      <Trans>{ph({ channel: s.channel })} at {ph({ url: s.url })}</Trans>
                    </div>
                    <div className="muted">
                      {s.publisherKey ? (
                        <>
                          <Trans>Publisher key pinned: <code className="rule-key">{ph({ publisherKey: s.publisherKey })}</code></Trans>
                        </>
                      ) : (
                        t`The first feed's key will be pinned.`
                      )}
                    </div>
                  </td>
                  <td>
                    {s.revision ?? "–"}
                    <div className="muted">{plural({ entries: s.entries }, { one: "# entry", other: "# entries" })}</div>
                  </td>
                  <td>
                    {s.lastChecked ? <When ms={s.lastChecked} /> : <span className="muted"><Trans>not yet</Trans></span>}
                    {s.lastError && <div className="error-text">{said(s.lastError)}</div>}
                  </td>
                  <td>
                    <button type="button" disabled={busy} onClick={() => void act(() => rulesApi.refresh(s.id))}>
                      <Trans>Check now</Trans>
                    </button>{" "}
                    <button type="button" className="danger" disabled={busy} onClick={() => void act(() => rulesApi.unsubscribe(s.id))}>
                      <Trans>Unsubscribe</Trans>
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        <NewSubscription busy={busy} act={act} />
      </section>
    </>
  );
}

type Act = (f: () => Promise<unknown>) => Promise<boolean>;

function NewChannel({ rules, busy, act }: { rules: RuleInfo[]; busy: boolean; act: Act }) {
  const [open, setOpen] = useState(false);
  const [id, setId] = useState("");
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [kind, setKind] = useState<ChannelSelector["kind"]>("label");
  const [label, setLabel] = useState("");
  const [tag, setTag] = useState("");
  const [ruleId, setRuleId] = useState(rules[0]?.id ?? "");
  const [metainfo, setMetainfo] = useState(true);

  if (!open) {
    return (
      <button type="button" onClick={() => setOpen(true)}>
        <Trans>New channel…</Trans>
      </button>
    );
  }
  async function submit(e: FormEvent) {
    e.preventDefault();
    const ok = await act(() =>
      rulesApi.createChannel({
        id: id.trim(),
        name: name.trim(),
        description: description.trim(),
        selector: kind === "label" ? { kind, label: label.trim() } : kind === "tag" ? { kind, tag: tag.trim() } : { kind, ruleId },
        includeMetainfo: metainfo,
        enabled: true,
      }),
    );
    if (ok) setOpen(false);
  }
  return (
    <form className="rule-subform" onSubmit={(e) => void submit(e)}>
      <div className="field-row">
        <label className="field">
          <span>
            <Trans>Id <span className="muted">(lowercase, digits, -)</span></Trans>
          </span>
          <input required pattern="[a-z][a-z0-9-]{0,63}" value={id} onChange={(e) => setId(e.target.value)} />
        </label>
        <label className="field grow">
          <span><Trans>Name</Trans></span>
          <input required value={name} onChange={(e) => setName(e.target.value)} />
        </label>
      </div>
      <label className="field">
        <span><Trans>Description</Trans></span>
        <input value={description} onChange={(e) => setDescription(e.target.value)} />
      </label>
      <div className="field-row">
        <label className="field">
          <span><Trans>Publish</Trans></span>
          <select value={kind} onChange={(e) => setKind(e.target.value as ChannelSelector["kind"])}>
            <option value="label"><Trans>every torrent with a label</Trans></option>
            <option value="tag"><Trans>every torrent with a tag</Trans></option>
            <option value="rule" disabled={rules.length === 0}>
              <Trans>what a rule keeps</Trans>
            </option>
          </select>
        </label>
        {kind === "label" ? (
          <label className="field grow">
            <span><Trans>Label</Trans></span>
            <input required value={label} onChange={(e) => setLabel(e.target.value)} />
          </label>
        ) : kind === "tag" ? (
          <label className="field grow">
            <span><Trans>Tag</Trans></span>
            <input required value={tag} onChange={(e) => setTag(e.target.value)} />
          </label>
        ) : (
          <label className="field grow">
            <span><Trans>Rule</Trans></span>
            <select value={ruleId} onChange={(e) => setRuleId(e.target.value)}>
              {rules.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.rule.name}
                </option>
              ))}
            </select>
          </label>
        )}
      </div>
      <label className="check">
        <input type="checkbox" checked={metainfo} onChange={(e) => setMetainfo(e.target.checked)} />
        <Trans>Include the .torrent files (otherwise magnet links only)</Trans>
      </label>
      <div className="actions start">
        <button type="submit" className="primary" disabled={busy}>
          <Trans>Create</Trans>
        </button>
        <button type="button" onClick={() => setOpen(false)}>
          <Trans>Cancel</Trans>
        </button>
      </div>
    </form>
  );
}

function NewSubscription({ busy, act }: { busy: boolean; act: Act }) {
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("https://");
  const [channel, setChannel] = useState("");
  const [token, setToken] = useState("");
  const [trustKind, setTrustKind] = useState<SubscriptionTrust["kind"]>("pinned");
  const [pin, setPin] = useState("");
  const [caPem, setCaPem] = useState("");
  const [key, setKey] = useState("");
  const [interval, setIntervalMinutes] = useState(30);

  if (!open) {
    return (
      <button type="button" onClick={() => setOpen(true)}>
        <Trans>Subscribe to a channel…</Trans>
      </button>
    );
  }
  async function submit(e: FormEvent) {
    e.preventDefault();
    const trust: SubscriptionTrust =
      trustKind === "pinned" ? { kind: "pinned", pin: pin.trim() }
      : trustKind === "privateCa" ? { kind: "privateCa", caPem }
      : { kind: "os" };
    const ok = await act(() =>
      rulesApi.subscribe({
        name: name.trim(),
        url: url.trim(),
        channel: channel.trim(),
        token: token.trim() || null,
        trust,
        publisherKey: key.trim() || null,
        intervalMinutes: interval,
        enabled: true,
      }),
    );
    if (ok) setOpen(false);
  }
  return (
    <form className="rule-subform" onSubmit={(e) => void submit(e)} autoComplete="off">
      <div className="field-row">
        <label className="field grow">
          <span><Trans>Name</Trans></span>
          <input required value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        <label className="field grow">
          <span><Trans>Publisher's address</Trans></span>
          <input required type="url" value={url} onChange={(e) => setUrl(e.target.value)} />
        </label>
        <label className="field">
          <span><Trans>Channel id</Trans></span>
          <input required value={channel} onChange={(e) => setChannel(e.target.value)} />
        </label>
      </div>
      <label className="field">
        <span>
          <Trans>API token for the publisher <span className="muted">(a read-only token is enough; it is never shown again)</span></Trans>
        </span>
        <input type="password" value={token} onChange={(e) => setToken(e.target.value)} />
      </label>
      <div className="field-row">
        <label className="field">
          <span><Trans>Trust its certificate</Trans></span>
          <select value={trustKind} onChange={(e) => setTrustKind(e.target.value as SubscriptionTrust["kind"])}>
            <option value="pinned"><Trans>by its pairing code (self-signed)</Trans></option>
            <option value="os"><Trans>through this computer (a public CA)</Trans></option>
            <option value="privateCa"><Trans>through a private CA</Trans></option>
          </select>
        </label>
        {trustKind === "pinned" && (
          <label className="field grow">
            <span>
              <Trans>Pairing code <span className="muted">(shown in the publisher's Settings, ABCD-EFGH-…)</span></Trans>
            </span>
            <input required value={pin} onChange={(e) => setPin(e.target.value)} />
          </label>
        )}
      </div>
      {trustKind === "privateCa" && (
        <label className="field">
          <span><Trans>CA certificate (PEM)</Trans></span>
          <textarea required rows={4} value={caPem} onChange={(e) => setCaPem(e.target.value)} />
        </label>
      )}
      <div className="field-row">
        <label className="field grow">
          <span>
            <Trans>Publisher's channel key <span className="muted">(from its Rules page; empty: pin the first feed's key)</span></Trans>
          </span>
          <input value={key} onChange={(e) => setKey(e.target.value)} />
        </label>
        <label className="field">
          <span><Trans>Check every (minutes)</Trans></span>
          <input type="number" min={5} max={10080} value={interval} onChange={(e) => setIntervalMinutes(Number(e.target.value) || 30)} />
        </label>
      </div>
      <div className="actions start">
        <button type="submit" className="primary" disabled={busy}>
          <Trans>Subscribe</Trans>
        </button>
        <button type="button" onClick={() => setOpen(false)}>
          <Trans>Cancel</Trans>
        </button>
      </div>
    </form>
  );
}
