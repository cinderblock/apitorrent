// Create or edit a connection profile: a remote server (URL, certificate trust, sign-in,
// folder mappings) or the core running on this computer.

import { useEffect, useRef, useState } from "react";

import {
  desktop,
  type LanSettings,
  type MappingStatus,
  type PathMapping,
  type ProbeView,
  type Profile,
  type PairingStarted,
  type PairingStatus,
  type ProfileView,
  type Suggestion,
  type Trust,
} from "./bridge";
import { FolderInput } from "./FolderInput";
import { describe, splitList } from "./util";

export type SignInMethod = "browser" | "token" | "apiToken";

interface Props {
  /** The profile to edit, or a fresh one to create. */
  initial: ProfileView;
  /** This profile is the active connection (so its mappings can be checked). */
  connected: boolean;
  /** True when nothing is connected yet, so saving a new profile should connect right away. */
  autoConnect: boolean;
  onSaved: (p: ProfileView, shouldConnect: boolean) => void;
  onCancel: () => void;
}

export function newRemote(): ProfileView {
  return { id: "", name: "", mode: "remote", baseUrl: "", trust: { kind: "os" }, mappings: [], hasToken: false };
}

export function newLocal(): ProfileView {
  return { id: "", name: "This computer", mode: "local", dataDir: null, downloadDir: null, peerPort: 0, lan: null, hasToken: false };
}

/** Add `https://` when a server address has no scheme; leave explicit schemes alone. */
export function normalizeServerUrl(raw: string): string {
  const s = raw.trim();
  if (!s) return "";
  return s.includes("://") ? s : `https://${s}`;
}

/** Fallback profile name derived from a server URL's hostname, or empty if unparseable. */
export function defaultProfileName(rawUrl: string): string {
  const url = normalizeServerUrl(rawUrl);
  if (!url) return "";
  try {
    return new URL(url).hostname;
  } catch {
    return "";
  }
}

/** Whether a connection error looks like an untrusted TLS certificate. */
export function looksLikeTlsError(message: string): boolean {
  return /\b(certificate|cert|tls|self[- ]signed|unknown issuer|unknown ca|untrusted|invalid peer)\b/i.test(message);
}

/** The sign-in method to show first: browser approval, unless editing an API-token profile. */
export function initialSignInMethod(initial: ProfileView): SignInMethod {
  return initial.mode === "remote" && initial.hasToken && !initial.device ? "apiToken" : "browser";
}

export interface SubmitButtonState {
  label: string;
  primary: boolean;
}

/** Label and emphasis for the form's main submit button. */
export function primarySubmitState(opts: {
  isNew: boolean;
  autoConnect: boolean;
  mode: "remote" | "local";
  signInMethod: SignInMethod;
  hasRegToken: boolean;
  hasApiToken: boolean;
  hasPairing: boolean;
  busyLabel: string | null;
}): SubmitButtonState {
  if (opts.busyLabel) return { label: opts.busyLabel, primary: true };
  if (opts.mode === "local") {
    return { label: opts.isNew && opts.autoConnect ? "Save & start" : "Save", primary: true };
  }
  if (opts.hasPairing) {
    return { label: opts.isNew && opts.autoConnect ? "Save & connect" : "Save", primary: true };
  }
  if (opts.signInMethod === "token") {
    if (opts.isNew) return { label: opts.autoConnect ? "Register & connect" : "Register & save", primary: true };
    return { label: opts.hasRegToken ? "Register & save" : "Save", primary: true };
  }
  if (opts.signInMethod === "apiToken") {
    if (opts.isNew) return { label: opts.autoConnect ? "Save & connect" : "Save", primary: true };
    return { label: "Save", primary: true };
  }
  return { label: "Save", primary: !opts.isNew };
}

/** A browser approval in progress or decided. */
type PairView = { started: PairingStarted; status: PairingStatus["status"]; deviceName?: string };

export function ProfileEditor({ initial, connected, autoConnect, onSaved, onCancel }: Props) {
  const isNew = initial.id === "";
  const remote = initial.mode === "remote" ? initial : null;
  const local = initial.mode === "local" ? initial : null;

  const [name, setName] = useState(initial.name);
  const [error, setError] = useState<string | null>(null);
  const [busyLabel, setBusyLabel] = useState<string | null>(null);
  const busy = busyLabel !== null;

  // Remote server settings
  const [baseUrl, setBaseUrl] = useState(remote?.baseUrl ?? "");
  const [trust, setTrust] = useState<Trust>(remote?.trust ?? { kind: "os" });
  const [certOpen, setCertOpen] = useState((remote?.trust.kind ?? "os") !== "os");
  const [mappings, setMappings] = useState<PathMapping[]>(remote?.mappings ?? []);
  const [mappingsOpen, setMappingsOpen] = useState((remote?.mappings.length ?? 0) > 0);

  // Remote sign-in
  const [signInMethod, setSignInMethod] = useState<SignInMethod>(() => initialSignInMethod(initial));
  const [deviceName, setDeviceName] = useState("");
  const [regToken, setRegToken] = useState("");
  const [regUser, setRegUser] = useState("");
  const [token, setToken] = useState("");
  const [removeToken, setRemoveToken] = useState(false);
  const [pair, setPair] = useState<PairView | null>(null);
  const [pairingId, setPairingId] = useState<string | null>(null);
  const [registeredDevice, setRegisteredDevice] = useState<string | null>(null);
  const livePairing = useRef<string | null>(null);

  // Local profile settings
  const [peerPort, setPeerPort] = useState(local?.peerPort ?? 0);
  const [downloadDir, setDownloadDir] = useState(local?.downloadDir ?? "");
  const [dataDir, setDataDir] = useState(local?.dataDir ?? "");
  const [lan, setLan] = useState<LanSettings | null>(local?.lan ?? null);

  const normalizedUrl = normalizeServerUrl(baseUrl);
  const unpinnedSelfSigned = initial.mode === "remote" && trust.kind === "pinned" && trust.spkiSha256 === "";

  // Latest form values, so an async browser approval always saves current fields.
  const latest = useRef({ name, normalizedUrl, trust, mappings, remoteDevice: remote?.device ?? null, onSaved });
  latest.current = { name, normalizedUrl, trust, mappings, remoteDevice: remote?.device ?? null, onSaved };

  function cancelLivePairing() {
    if (livePairing.current) {
      void desktop.pairCancel(livePairing.current);
      livePairing.current = null;
    }
    setPair(null);
    setPairingId(null);
    setRegisteredDevice(null);
  }

  // Drop any unsaved pairing when the editor unmounts.
  useEffect(
    () => () => {
      if (livePairing.current) void desktop.pairCancel(livePairing.current);
    },
    [],
  );

  // Save the current profile (used both by form submit and by auto-save after browser approval).
  async function persistProfile(opts: { pairing?: string | null; tokenArg?: string; shouldConnect: boolean; label: string }) {
    const cur = latest.current;
    const resolvedName =
      initial.mode === "remote" ? cur.name.trim() || defaultProfileName(cur.normalizedUrl) || "Server" : cur.name.trim();
    const profile: Profile =
      initial.mode === "remote"
        ? {
            id: initial.id,
            name: resolvedName,
            mode: "remote",
            baseUrl: cur.normalizedUrl,
            trust: cur.trust,
            mappings: cur.mappings,
            device: cur.remoteDevice,
          }
        : {
            id: initial.id,
            name: resolvedName,
            mode: "local",
            peerPort,
            downloadDir: downloadDir.trim() || null,
            dataDir: dataDir.trim() || null,
            lan,
          };
    setBusyLabel(opts.label);
    setError(null);
    try {
      const saved = await desktop.saveProfile(profile, opts.tokenArg, opts.pairing ?? undefined);
      livePairing.current = null;
      const canConnect = saved.mode === "local" || saved.hasToken;
      cur.onSaved(saved, opts.shouldConnect && canConnect);
    } catch (err) {
      setError(describe(err));
    } finally {
      setBusyLabel(null);
    }
  }

  // Poll while a browser approval waits; auto-save new profiles as soon as approved.
  useEffect(() => {
    if (!pair || pair.status !== "pending") return;
    const id = pair.started.pairingId;
    const t = setTimeout(() => {
      desktop.pairPoll(id).then(
        (s) => {
          if (livePairing.current !== id) return;
          const approvedName = s.status === "approved" ? s.deviceName : undefined;
          setPair({ ...pair, status: s.status, deviceName: approvedName });
          if (s.status === "approved") {
            setPairingId(id);
            if (isNew) {
              void persistProfile({
                pairing: id,
                shouldConnect: autoConnect,
                label: autoConnect ? "Connecting…" : "Saving…",
              });
            }
          }
        },
        (e: unknown) => {
          if (livePairing.current !== id) return;
          setError(describe(e));
          setPair({ ...pair, status: "expired" });
        },
      );
    }, pair.started.intervalSecs * 1000);
    return () => clearTimeout(t);
  }, [pair, isNew, autoConnect]);

  function handleBaseUrlChange(next: string) {
    if (normalizeServerUrl(next) !== normalizedUrl && (pair || pairingId)) {
      cancelLivePairing();
    }
    setBaseUrl(next);
  }

  function handleTrustChange(next: Trust) {
    if (pair || pairingId) cancelLivePairing();
    setTrust(next);
  }

  function handleMethodChange(next: SignInMethod) {
    if (next === signInMethod) return;
    if (pair || pairingId) cancelLivePairing();
    setError(null);
    setSignInMethod(next);
  }

  function reportSignInError(err: unknown) {
    const msg = describe(err);
    setError(msg);
    if (trust.kind === "os" && looksLikeTlsError(msg)) setCertOpen(true);
  }

  async function startBrowserApproval() {
    if (!normalizedUrl) {
      setError("Enter the server URL first.");
      return;
    }
    if (unpinnedSelfSigned) {
      setCertOpen(true);
      setError("Pin the server's key under Certificate before signing in.");
      return;
    }
    cancelLivePairing();
    setBusyLabel("Opening browser…");
    setError(null);
    try {
      const started = await desktop.pairStart(normalizedUrl, trust, deviceName.trim() || undefined);
      livePairing.current = started.pairingId;
      setPair({ started, status: "pending" });
      await desktop.pairOpen(started.pairingId).catch(() => {});
    } catch (err) {
      reportSignInError(err);
    } finally {
      setBusyLabel(null);
    }
  }

  async function registerAndSave() {
    if (!normalizedUrl) {
      setError("Enter the server URL first.");
      return;
    }
    if (unpinnedSelfSigned) {
      setCertOpen(true);
      setError("Pin the server's key under Certificate before signing in.");
      return;
    }
    cancelLivePairing();
    setBusyLabel(isNew && autoConnect ? "Connecting…" : "Registering…");
    setError(null);
    try {
      const started = await desktop.pairStart(normalizedUrl, trust, deviceName.trim() || undefined, {
        token: regToken.trim(),
        username: regUser.trim() || null,
        displayName: null,
      });
      livePairing.current = started.pairingId;
      const status = await desktop.pairPoll(started.pairingId);
      if (status.status !== "approved") {
        setError(status.status === "denied" ? "The registration token was refused." : "The registration token expired.");
        cancelLivePairing();
        return;
      }
      // Keep the approved pairing in state so a keychain or save error can be retried without re-registering.
      setPairingId(started.pairingId);
      setRegisteredDevice(status.deviceName);
      await persistProfile({
        pairing: started.pairingId,
        shouldConnect: isNew && autoConnect,
        label: isNew && autoConnect ? "Connecting…" : "Saving…",
      });
    } catch (err) {
      cancelLivePairing();
      reportSignInError(err);
      setBusyLabel(null);
    }
  }

  async function saveWithoutSignIn() {
    if (unpinnedSelfSigned) {
      setCertOpen(true);
      setError("Pin the server's key under Certificate before saving.");
      return;
    }
    await persistProfile({ shouldConnect: false, label: "Saving…" });
  }

  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setError(null);

    if (initial.mode === "local") {
      await persistProfile({ shouldConnect: isNew && autoConnect, label: isNew && autoConnect ? "Starting…" : "Saving…" });
      return;
    }

    if (unpinnedSelfSigned) {
      setCertOpen(true);
      setError("Pin the server's key under Certificate before saving.");
      return;
    }

    // Adding a new server on the browser tab: pressing Enter starts browser approval.
    if (isNew && signInMethod === "browser" && !pairingId) {
      if (pair?.status !== "pending") await startBrowserApproval();
      return;
    }

    // Registration token entered and not yet redeemed: register and save in one step.
    if (signInMethod === "token" && !pairingId && regToken.trim() !== "") {
      await registerAndSave();
      return;
    }

    const tokenArg = pairingId
      ? undefined
      : signInMethod === "apiToken"
        ? token.trim()
          ? token.trim()
          : removeToken
            ? ""
            : undefined
        : undefined;

    await persistProfile({
      pairing: pairingId,
      tokenArg,
      shouldConnect: isNew && autoConnect,
      label: isNew && autoConnect && (pairingId || token.trim()) ? "Connecting…" : "Saving…",
    });
  }

  const submitState = primarySubmitState({
    isNew,
    autoConnect,
    mode: initial.mode,
    signInMethod,
    hasRegToken: regToken.trim() !== "",
    hasApiToken: token.trim() !== "",
    hasPairing: pairingId !== null,
    busyLabel,
  });

  const showSaveWithoutSignIn = isNew && initial.mode === "remote" && signInMethod === "browser" && !pairingId;
  const submitDisabled =
    busy ||
    (initial.mode === "remote" &&
      isNew &&
      !pairingId &&
      (normalizedUrl === "" ||
        unpinnedSelfSigned ||
        (signInMethod === "token" && regToken.trim() === "") ||
        (signInMethod === "apiToken" && token.trim() === "")));

  const namePlaceholder = initial.mode === "remote" ? defaultProfileName(baseUrl) || "Seedbox" : "This computer";

  return (
    <form onSubmit={(e) => void onSubmit(e)} className="profile-editor">
      <h2>{initial.id ? `Edit ${initial.name}` : initial.mode === "remote" ? "Connect to a server" : "Run apitorrent on this computer"}</h2>

      {initial.mode === "remote" ? (
        <>
          <div className="field-row">
            <label className="field url-field">
              <span>Server URL</span>
              <input
                value={baseUrl}
                required
                autoFocus={isNew}
                inputMode="url"
                autoComplete="url"
                spellCheck={false}
                onChange={(e) => handleBaseUrlChange(e.target.value)}
                placeholder="https://torrents.example.com"
              />
            </label>
            <label className="field name-field">
              <span>
                Name {!isNew ? null : <span className="optional">optional</span>}
              </span>
              <input value={name} required={!isNew} onChange={(e) => setName(e.target.value)} placeholder={namePlaceholder} />
            </label>
          </div>
          <p className="hint muted">Use https:// (or http://localhost for an SSH tunnel).</p>

          <TrustField
            baseUrl={normalizedUrl}
            trust={trust}
            setTrust={handleTrustChange}
            open={certOpen}
            setOpen={setCertOpen}
          />

          <fieldset className="settings-section signin-section">
            <legend>Sign in</legend>
            {remote?.device && !pair && !pairingId && (
              <p className="hint">
                Signed in as <strong>{remote.device.name}</strong>. Sign in again below to replace it.
              </p>
            )}
            {!remote?.device && initial.hasToken && !pair && !pairingId && <p className="hint">Signed in with an API token.</p>}

            <div className="segmented" role="radiogroup" aria-label="Sign-in method">
              {(
                [
                  ["browser", "Approve in browser"],
                  ["token", "Registration token"],
                  ["apiToken", "API token"],
                ] as const
              ).map(([value, label]) => (
                <button
                  key={value}
                  type="button"
                  role="radio"
                  aria-checked={signInMethod === value}
                  disabled={busy}
                  onClick={() => handleMethodChange(value)}
                >
                  {label}
                </button>
              ))}
            </div>

            {signInMethod === "browser" && (
              <div className="signin-panel">
                <p className="hint muted">Opens the server in your browser so you can approve this app with your account or passkey.</p>
                <label className="field">
                  <span>
                    Device name <span className="optional">optional</span>
                  </span>
                  <input
                    value={deviceName}
                    placeholder="This computer's name"
                    disabled={busy || pair?.status === "pending"}
                    onChange={(e) => setDeviceName(e.target.value)}
                  />
                </label>
                {unpinnedSelfSigned && <p className="hint muted">Pin the server's key under Certificate first.</p>}
                {(!pair || pair.status === "denied" || pair.status === "expired") && (
                  <button
                    type={isNew ? "submit" : "button"}
                    className={isNew ? "primary" : undefined}
                    disabled={busy || unpinnedSelfSigned || normalizedUrl === ""}
                    onClick={isNew ? undefined : () => void startBrowserApproval()}
                  >
                    {busy && isNew ? busyLabel : pair ? "Try again" : remote?.device ? "Approve in browser again" : "Approve in browser"}
                  </button>
                )}
                {pair && (
                  <PairProgress
                    pair={pair}
                    busy={busy}
                    saveLabel={isNew && autoConnect ? "Save & connect" : "Save"}
                    autoSaving={isNew && busy}
                    autoConnect={autoConnect}
                    onCancel={cancelLivePairing}
                  />
                )}
              </div>
            )}

            {signInMethod === "token" && (
              <div className="signin-panel">
                <p className="hint muted">
                  One-time token from <code>apitorrentd register-device</code>, or from a new server's startup log (
                  <code>journalctl -u apitorrentd</code>).
                </p>
                <label className="field">
                  <span>Registration token</span>
                  <input
                    className="mono"
                    value={regToken}
                    placeholder="Paste token from the server"
                    autoComplete="off"
                    spellCheck={false}
                    disabled={busy || pairingId !== null}
                    onChange={(e) => setRegToken(e.target.value)}
                  />
                </label>
                <div className="field-row">
                  <label className="field grow">
                    <span>
                      First admin username <span className="optional">new server only</span>
                    </span>
                    <input
                      value={regUser}
                      placeholder="Only if no accounts exist"
                      disabled={busy || pairingId !== null}
                      onChange={(e) => setRegUser(e.target.value)}
                    />
                  </label>
                  <label className="field grow">
                    <span>
                      Device name <span className="optional">optional</span>
                    </span>
                    <input
                      value={deviceName}
                      placeholder="This computer's name"
                      disabled={busy || pairingId !== null}
                      onChange={(e) => setDeviceName(e.target.value)}
                    />
                  </label>
                </div>
                {unpinnedSelfSigned && <p className="hint muted">Pin the server's key under Certificate first.</p>}
                {pairingId && registeredDevice && (
                  <p className="ok-text">
                    Registered as {registeredDevice}. Press {submitState.label} to finish.
                  </p>
                )}
              </div>
            )}

            {signInMethod === "apiToken" && (
              <div className="signin-panel">
                <p className="hint muted">
                  Create one in the server's web UI under Account → API tokens (scope <strong>full</strong> to manage torrents, <strong>read</strong>{" "}
                  to watch only).
                </p>
                <label className="field">
                  <span>{initial.hasToken && !remote?.device ? "Replace saved API token" : "API token"}</span>
                  <input
                    type="password"
                    className="mono"
                    autoComplete="off"
                    spellCheck={false}
                    value={token}
                    placeholder={initial.hasToken && !remote?.device ? "Leave empty to keep saved token" : "apt_…"}
                    onChange={(e) => setToken(e.target.value)}
                  />
                </label>
                {initial.hasToken && (
                  <label className="check">
                    <input type="checkbox" checked={removeToken} onChange={(e) => setRemoveToken(e.target.checked)} />
                    Remove the saved token
                  </label>
                )}
              </div>
            )}
          </fieldset>

          <MappingsField
            mappings={mappings}
            setMappings={setMappings}
            connected={connected}
            open={mappingsOpen}
            setOpen={setMappingsOpen}
          />
        </>
      ) : (
        <>
          <label className="field">
            <span>Name</span>
            <input value={name} required onChange={(e) => setName(e.target.value)} placeholder="This computer" />
          </label>
          <div className="field-row">
            <label className="field grow">
              <span>
                Download folder <span className="muted">(empty: Downloads\apitorrent)</span>
              </span>
              <FolderInput value={downloadDir} onChange={setDownloadDir} placeholder="Default" pickerTitle="Download folder" />
            </label>
            <label className="field">
              <span>
                BitTorrent port <span className="muted">(empty: picked once, then kept)</span>
              </span>
              <input
                type="number"
                min={1}
                max={65534}
                placeholder="Automatic"
                value={peerPort || ""}
                onChange={(e) => setPeerPort(Math.min(65534, Math.max(0, Math.floor(Number(e.target.value) || 0))))}
              />
            </label>
          </div>
          <label className="field">
            <span>
              Data folder <span className="muted">(databases and state; empty: the app's own folder)</span>
            </span>
            <FolderInput value={dataDir} onChange={setDataDir} placeholder="Default" pickerTitle="Data folder" />
          </label>
          <LanField lan={lan} setLan={setLan} />
        </>
      )}

      {error && <p className="error-text">{error}</p>}
      <div className="actions">
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
        {showSaveWithoutSignIn ? (
          <button type="button" disabled={busy || normalizedUrl === "" || unpinnedSelfSigned} onClick={() => void saveWithoutSignIn()}>
            Save without signing in
          </button>
        ) : (
          <button type="submit" className={submitState.primary ? "primary" : undefined} disabled={submitDisabled}>
            {submitState.label}
          </button>
        )}
      </div>
    </form>
  );
}

function PairProgress({
  pair,
  busy,
  saveLabel,
  autoSaving,
  autoConnect,
  onCancel,
}: {
  pair: PairView;
  busy: boolean;
  saveLabel: string;
  autoSaving: boolean;
  autoConnect: boolean;
  onCancel: () => void;
}) {
  const { started, status } = pair;
  if (status === "approved") {
    return (
      <p className="ok-text">
        Approved as {pair.deviceName}.{" "}
        {autoSaving ? (autoConnect ? "Connecting…" : "Saving…") : `Press ${saveLabel} to keep it.`}
      </p>
    );
  }
  if (status === "denied") return <p className="error-text">The request was refused on the server.</p>;
  if (status === "expired") return <p className="error-text">The request expired. Try again.</p>;
  return (
    <div className="pair-progress" role="status">
      <p>
        Confirm this code in your browser: <code className="key pair-code">{started.userCode}</code>
      </p>
      <p className="hint muted">
        Check that the page shows the same code, then approve.{" "}
        <button type="button" className="link" onClick={() => void desktop.pairOpen(started.pairingId)}>
          Open browser again
        </button>{" "}
        or enter it under Account → Paired devices.
        {started.bound && " Bound to the pinned server key."}
      </p>
      <div className="inline-edit">
        <span className="muted">Waiting for approval…</span>
        <button type="button" className="link" disabled={busy} onClick={onCancel}>
          Cancel
        </button>
      </div>
    </div>
  );
}

function TrustField({
  baseUrl,
  trust,
  setTrust,
  open,
  setOpen,
}: {
  baseUrl: string;
  trust: Trust;
  setTrust: (t: Trust) => void;
  open: boolean;
  setOpen: (open: boolean) => void;
}) {
  const [code, setCode] = useState("");
  const [probe, setProbe] = useState<ProbeView | null>(null);
  const [message, setMessage] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setMessage(null);
    try {
      await action();
    } catch (err) {
      setMessage({ ok: false, text: describe(err) });
    } finally {
      setBusy(false);
    }
  }

  const pinKey = () =>
    run(async () => {
      const t = await desktop.pair(baseUrl, code);
      setTrust(t);
      setMessage({ ok: true, text: "Key matches and is pinned." });
    });

  const check = () =>
    run(async () => {
      // Not pinned yet: pinning with the typed code checks the connection too.
      if (trust.kind === "pinned" && trust.spkiSha256 === "") {
        if (code.trim() === "") {
          setMessage({ ok: false, text: "Enter the server's key code, then press Pin key." });
          return;
        }
        const t = await desktop.pair(baseUrl, code);
        setTrust(t);
        setMessage({ ok: true, text: "Key matches and is pinned." });
        return;
      }
      const p = await desktop.probe(baseUrl, trust);
      setProbe(p);
      setMessage(p.accepted ? { ok: true, text: "The server's certificate is trusted." } : { ok: false, text: p.error ?? "Certificate not trusted." });
    });

  async function loadCa(file: File | undefined) {
    if (!file) return;
    const text = await file.text();
    if (!text.includes("-----BEGIN CERTIFICATE-----")) {
      setMessage({ ok: false, text: `${file.name} isn't a PEM certificate file.` });
      return;
    }
    setTrust({ kind: "privateCa", caPem: text });
    setMessage(null);
  }

  const caCount = trust.kind === "privateCa" ? trust.caPem.split("-----BEGIN CERTIFICATE-----").length - 1 : 0;
  const summary =
    trust.kind === "os"
      ? "Standard HTTPS"
      : trust.kind === "pinned"
        ? trust.spkiSha256
          ? "Self-signed (key pinned)"
          : "Self-signed (not pinned yet)"
        : caCount > 0
          ? `Private CA (${caCount} loaded)`
          : "Private CA (no file chosen)";

  function selectKind(kind: Trust["kind"]) {
    setMessage(null);
    setProbe(null);
    if (kind === "os") setTrust({ kind: "os" });
    else if (kind === "pinned" && trust.kind !== "pinned") setTrust({ kind: "pinned", spkiSha256: "" });
    else if (kind === "privateCa" && trust.kind !== "privateCa") setTrust({ kind: "privateCa", caPem: "" });
  }

  return (
    <div className="profile-disclosure">
      <button type="button" className="disclosure-toggle" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span className="disclosure-chevron" aria-hidden="true">
          {open ? "▾" : "▸"}
        </span>
        Certificate: {summary}
      </button>
      {open && (
        <div className="disclosure-body">
          <div className="segmented" role="radiogroup" aria-label="Server certificate">
            {(
              [
                ["os", "Standard HTTPS"],
                ["pinned", "Self-signed"],
                ["privateCa", "Private CA"],
              ] as const
            ).map(([kind, label]) => (
              <button
                key={kind}
                type="button"
                role="radio"
                aria-checked={trust.kind === kind}
                disabled={busy}
                onClick={() => selectKind(kind)}
              >
                {label}
              </button>
            ))}
          </div>

          {trust.kind === "os" && (
            <p className="hint muted">Trusts certificates from a public CA or already trusted by this computer.</p>
          )}

          {trust.kind === "privateCa" && (
            <label className="field">
              <span>
                {caCount > 0
                  ? `${caCount} CA certificate${caCount === 1 ? "" : "s"} loaded. Choose another file to replace.`
                  : "CA certificate file (PEM)"}
              </span>
              <input type="file" accept=".pem,.crt,.cer" onChange={(e) => void loadCa(e.target.files?.[0])} />
            </label>
          )}

          {trust.kind === "pinned" && (
            <>
              {trust.spkiSha256 && (
                <p className="hint">
                  Pinned key <code className="key">{group(trust.spkiSha256)}</code>
                </p>
              )}
              <div className="inline-edit">
                <input
                  aria-label="Server key code"
                  className="pairing-code"
                  value={code}
                  spellCheck={false}
                  placeholder="ABCD-EFGH-IJKL-MNOP-QRST"
                  onChange={(e) => setCode(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      if (!busy && baseUrl !== "" && code.trim() !== "") void pinKey();
                    }
                  }}
                />
                <button type="button" disabled={busy || baseUrl === "" || code.trim() === ""} onClick={() => void pinKey()}>
                  Pin key
                </button>
              </div>
              <p className="hint muted">
                Shown when the server starts with <code>--tls-self-signed</code>, or under Settings → HTTPS.
              </p>
            </>
          )}

          <div className="inline-edit">
            <button type="button" disabled={busy || baseUrl === ""} onClick={() => void check()}>
              Check connection
            </button>
          </div>
          {probe?.presentedCode && (
            <p className="hint">
              Server key code: <code className="key">{probe.presentedCode}</code>
            </p>
          )}
          {message && <p className={message.ok ? "ok-text" : "error-text"}>{message.text}</p>}
        </div>
      )}
    </div>
  );
}

function group(hex: string): string {
  return hex.match(/.{1,4}/g)?.join(" ") ?? hex;
}

function MappingsField({
  mappings,
  setMappings,
  connected,
  open,
  setOpen,
}: {
  mappings: PathMapping[];
  setMappings: (m: PathMapping[]) => void;
  connected: boolean;
  open: boolean;
  setOpen: (open: boolean) => void;
}) {
  const [statuses, setStatuses] = useState<MappingStatus[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notes, setNotes] = useState<string[]>([]);

  const update = (i: number, m: Partial<PathMapping>) => {
    setMappings(mappings.map((old, j) => (i === j ? { ...old, ...m } : old)));
    setStatuses(null);
  };

  async function check() {
    setError(null);
    try {
      setStatuses(await desktop.checkMappings(mappings));
    } catch (err) {
      setError(describe(err));
    }
  }

  async function suggest() {
    setError(null);
    setNotes([]);
    try {
      const s = await desktop.suggestions();
      const known = new Set(mappings.map((m) => m.remote));
      const fresh = s.filter((x) => !known.has(x.remote));
      if (fresh.length === 0) {
        setError(s.length === 0 ? "The server reports no storage roots." : "Every storage root already has a mapping.");
        return;
      }
      const next = [...mappings, ...fresh.map((x) => ({ remote: x.remote, local: x.local ?? "" }))];
      setMappings(next);
      setNotes(fresh.map(suggestionNote).filter((n): n is string => n !== null));
      // Show at once which of them work.
      setStatuses(await desktop.checkMappings(next));
    } catch (err) {
      setError(describe(err));
    }
  }

  return (
    <div className="profile-disclosure">
      <button type="button" className="disclosure-toggle" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span className="disclosure-chevron" aria-hidden="true">
          {open ? "▾" : "▸"}
        </span>
        Folder mappings{mappings.length > 0 ? ` (${mappings.length})` : " (optional)"}
      </button>
      {open && (
        <div className="disclosure-body">
          <p className="hint muted">
            Map folders on the server to where this computer reaches them (a network share, say) to open downloads in your file manager. Verified by the
            server's <code>.apitorrent-root</code> marker.
          </p>
          {mappings.length > 0 && (
            <table className="files mappings">
              <thead>
                <tr>
                  <th>On the server</th>
                  <th>On this computer</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {mappings.map((m, i) => (
                  <tr key={i}>
                    <td>
                      <input
                        aria-label="Folder on the server"
                        value={m.remote}
                        placeholder="/srv/torrents"
                        onChange={(e) => update(i, { remote: e.target.value })}
                      />
                    </td>
                    <td>
                      <FolderInput
                        aria-label="Folder on this computer"
                        value={m.local}
                        placeholder="\\nas\torrents or /mnt/torrents"
                        pickerTitle={m.remote ? `Where this computer reaches ${m.remote}` : "Folder on this computer"}
                        onChange={(local) => update(i, { local })}
                      />
                      {statuses?.[i] && (
                        <span className={statuses[i].verified ? "ok-text" : "error-text"}>
                          {statuses[i].verified ? "Verified" : statuses[i].problem}
                        </span>
                      )}
                    </td>
                    <td>
                      <button type="button" className="link" onClick={() => setMappings(mappings.filter((_, j) => j !== i))}>
                        Remove
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
          <div className="inline-edit">
            <button type="button" onClick={() => setMappings([...mappings, { remote: "", local: "" }])}>
              Add mapping
            </button>
            <button type="button" disabled={!connected} onClick={() => void suggest()}>
              Suggest from the server
            </button>
            <button type="button" disabled={!connected || mappings.length === 0} onClick={() => void check()}>
              Check mappings
            </button>
          </div>
          {!connected && <p className="hint muted">Connect with this profile to check mappings against the server.</p>}
          {notes.length > 0 && (
            <ul className="hint muted">
              {notes.map((n) => (
                <li key={n}>{n}</li>
              ))}
            </ul>
          )}
          {error && <p className="error-text">{error}</p>}
        </div>
      )}
    </div>
  );
}

/** What to tell the user about a suggestion that isn't ready to use; null when it is. */
export function suggestionNote(s: Suggestion): string | null {
  if (s.verified) return null;
  if (s.local !== null && s.via !== null) {
    return `${s.remote}: the server shares it as ${s.via}, but its marker can't be read through ${s.local} yet. Check that the share is reachable and that you can sign in to it, then press Check mappings.`;
  }
  if (s.locators.length > 0) {
    return `${s.remote}: the server shares it as ${s.locators.join(" or ")}. Mount that share on this computer, then suggest again, or type where it is.`;
  }
  return `${s.remote}: the server's admin hasn't said where it's shared (Settings → Files → Storage roots). Type where this computer reaches it.`;
}

function LanField({ lan, setLan }: { lan: LanSettings | null; setLan: (l: LanSettings | null) => void }) {
  const on = lan !== null;
  const l = lan ?? { listen: "0.0.0.0:8742", trustedProxies: [], publicUrls: [], allowInsecureLan: false, https: true };
  // The lists are edited as text, so a half-typed "a, " keeps its comma.
  const [proxiesText, setProxiesText] = useState(l.trustedProxies.join(", "));
  const [urlsText, setUrlsText] = useState(l.publicUrls.join(", "));
  return (
    <fieldset className="settings-section">
      <legend>Network access</legend>
      <label className="check">
        <input type="checkbox" checked={on} onChange={(e) => setLan(e.target.checked ? l : null)} />
        Also serve the web UI and API to other devices, like the daemon does
      </label>
      {on && (
        <div className="indent">
          <p className="hint muted">
            Everyone on the network must sign in; the first account is created with a one-time setup link shown here once this profile runs. This window
            never needs to sign in.
          </p>
          <label className="field">
            <span>Listen on</span>
            <input value={l.listen} onChange={(e) => setLan({ ...l, listen: e.target.value })} placeholder="0.0.0.0:8742" />
          </label>
          <label className="field">
            <span>
              Trusted reverse proxies <span className="muted">(addresses or networks, comma-separated)</span>
            </span>
            <input
              value={proxiesText}
              onChange={(e) => {
                setProxiesText(e.target.value);
                setLan({ ...l, trustedProxies: splitList(e.target.value) });
              }}
              placeholder="10.0.0.2"
            />
          </label>
          <label className="field">
            <span>
              Public https:// URLs <span className="muted">(through the proxy; passkeys work there)</span>
            </span>
            <input
              value={urlsText}
              onChange={(e) => {
                setUrlsText(e.target.value);
                setLan({ ...l, publicUrls: splitList(e.target.value) });
              }}
              placeholder="https://torrents.example.com"
            />
          </label>
          <label className="check">
            <input type="checkbox" checked={l.https} onChange={(e) => setLan({ ...l, https: e.target.checked })} />
            Serve HTTPS with a self-signed certificate
          </label>
          <p className="hint muted">
            Other apps pin this certificate using the code shown once it runs. Browsers warn about the certificate once, and sign in with a password
            (passkeys need a trusted certificate: use a reverse proxy with a public URL for those).
          </p>
          {!l.https && (
            <label className="check">
              <input type="checkbox" checked={l.allowInsecureLan} onChange={(e) => setLan({ ...l, allowInsecureLan: e.target.checked })} />
              Allow plain HTTP without a proxy
            </label>
          )}
          {!l.https && l.allowInsecureLan && (
            <p className="hint error-text">
              Passwords and session cookies then cross the network unencrypted, and browsers won't offer passkeys. Use a TLS reverse proxy if you can.
            </p>
          )}
        </div>
      )}
    </fieldset>
  );
}
