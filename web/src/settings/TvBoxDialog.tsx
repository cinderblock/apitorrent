// Settings → Media → "TVs somewhere else": makes the config file of `apitorrent-dlnad`, with a new
// API token that can only read shared media, and says how to set a machine up with it.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";

import { api, authApi } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";
import type { MediaSettings } from "../api/generated/MediaSettings";
import { Cancelled, describeError, withReauth } from "../auth/flow";
import { ReauthDialog } from "../auth/ReauthDialog";
import { saveFile } from "../components/saveFile";
import { desktop, isDesktop } from "../desktop/bridge";
import { said } from "../i18n/said";
import { useSpaceContext } from "../spaces/context";
import { serverBase } from "../spaces/prefix";
import { AmountInput, LinesInput, ListInput, Note, SettingCard, SettingRow, ToggleRow } from "./controls";
import { TV_PORT } from "./media";
import { CONFIG_FILE, DOWNLOADS_URL, INSTALLER, INSTALLER_URL, INSTALL_COMMAND, NEW_TV_BOX, codeOf, reachable, sharesAnything, tvBoxConfig, tvBoxProblem, type TvBoxDraft } from "./tvBox";

export function TvBoxCard({ saved }: { saved: MediaSettings }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <SettingCard
        title={t`TVs somewhere else`}
        description={t`Are your TVs on a different network from this server? apitorrent-dlnad is a small program for a computer on their network that is always on. It shows your TVs what this server shares, and does nothing else.`}
        footer={
          <button type="button" onClick={() => setOpen(true)}>
            <Trans>Set up a computer…</Trans>
          </button>
        }
      />
      {open && <TvBoxDialog saved={saved} onClose={() => setOpen(false)} />}
    </>
  );
}

/** The address this server is reached at, as far as this page knows. */
async function ownAddress(): Promise<string> {
  if (!isDesktop()) return reachable(`${location.origin}${serverBase()}`);
  const { profiles, activeId } = await desktop.state();
  const active = profiles.find((p) => p.id === activeId);
  if (!active) return "";
  return reachable(active.mode === "remote" ? active.baseUrl : (active.lan?.publicUrls[0] ?? ""));
}

function TvBoxDialog({ saved, onClose }: { saved: MediaSettings; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  const ctx = useSpaceContext();
  const [draft, setDraft] = useState<TvBoxDraft>(NEW_TV_BOX);
  const [selfSigned, setSelfSigned] = useState(false);
  const [config, setConfig] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [reauth, setReauth] = useState<{ status: AuthStatus; resolve: () => void; reject: (e: unknown) => void } | null>(null);

  useEffect(() => {
    dialog.current?.showModal();
    let live = true;
    // Only fills in what can be typed too.
    void ownAddress().then(
      (url) => live && setDraft((d) => ({ ...d, url: d.url || url })),
      () => {},
    );
    // Without the code of a self-signed certificate, the computer couldn't connect: say so.
    api.tls().then(
      (tls) => {
        const pairingCode = codeOf(tls);
        if (!live || pairingCode === "") return;
        setSelfSigned(true);
        setDraft((d) => ({ ...d, pairingCode }));
      },
      (e: unknown) => live && setError(describeError(e)),
    );
    return () => {
      live = false;
    };
  }, []);

  async function confirmIdentity() {
    const status = await authApi.status();
    await new Promise<void>((resolve, reject) => setReauth({ status, resolve, reject }));
  }

  async function run(what: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await what();
    } catch (e) {
      if (!(e instanceof Cancelled)) setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  async function save(text: string) {
    if (isDesktop()) await desktop.saveTvConfig(text);
    else saveFile(new Blob([text], { type: "application/toml" }), CONFIG_FILE);
  }

  const make = () =>
    run(async () => {
      const request = { name: draft.computer.trim(), scope: "read", purpose: "media", expiresInDays: null } as const;
      const { token } = await withReauth(() => authApi.createToken(request), confirmIdentity);
      const text = tvBoxConfig(draft, token);
      // Shown before it is saved: should that fail, the file is still here.
      setConfig(text);
      await save(text);
    });

  const nothing = ctx !== null && !sharesAnything(saved, ctx.current.id);
  return (
    <>
      <dialog ref={dialog} className="dialog wide tvb" onClose={onClose} aria-labelledby={`${id}-title`}>
        <h2 id={`${id}-title`}>
          <Trans>Set up a computer for your TVs</Trans>
        </h2>
        {config === null ? (
          <TvBoxForm
            draft={draft}
            set={(patch) => setDraft((d) => ({ ...d, ...patch }))}
            space={ctx && ctx.spaces.length > 1 ? ctx.current.name : null}
            nothing={nothing}
            selfSigned={selfSigned}
            busy={busy}
            error={error}
            onSubmit={(e) => {
              e.preventDefault();
              void make();
            }}
            onClose={onClose}
          />
        ) : (
          <TvBoxMade port={draft.port || TV_PORT} error={error} busy={busy} onSave={() => void run(() => save(config))} onClose={onClose} />
        )}
      </dialog>
      {reauth && (
        <ReauthDialog
          status={reauth.status}
          reason={t`Creating an API token needs a fresh sign-in.`}
          onDone={() => {
            reauth.resolve();
            setReauth(null);
          }}
          onCancel={() => {
            reauth.reject(new Cancelled());
            setReauth(null);
          }}
        />
      )}
    </>
  );
}

export function TvBoxForm({
  draft,
  set,
  space,
  nothing,
  selfSigned,
  busy,
  error,
  initialAdvanced = false,
  onSubmit,
  onClose,
}: {
  draft: TvBoxDraft;
  set: (patch: Partial<TvBoxDraft>) => void;
  /** The space whose media TVs will see; null when there is only one. */
  space: string | null;
  /** That space shares nothing yet. */
  nothing: boolean;
  /** The server made its certificate itself, so the program needs its pairing code. */
  selfSigned: boolean;
  busy: boolean;
  error: string | null;
  initialAdvanced?: boolean;
  onSubmit: (e: FormEvent) => void;
  onClose: () => void;
}) {
  const problem = tvBoxProblem(draft);
  return (
    <form onSubmit={onSubmit}>
      <p className="muted">
        <Trans>This makes a config file for apitorrent-dlnad, with a new API token that can only read shared media.</Trans>
        {space !== null && (
          <>
            {" "}
            <Trans>
              TVs will see what the space <strong>{ph({ name: space })}</strong> shares.
            </Trans>
          </>
        )}
      </p>
      {nothing && (
        <Note tone="warn">
          <Trans>Nothing is shared yet. Choose what to share under Shared media, and save. Until then, your TVs find nothing to play.</Trans>
        </Note>
      )}
      <SettingRow label={t`Computer name`} description={t`Identifies the computer you're setting up. Shown under Shared media access, where you can revoke its access, and never on your TVs.`} htmlFor="tvb-computer">
        <input
          id="tvb-computer"
          className="s-text"
          required
          value={draft.computer}
          maxLength={64}
          placeholder={t`Living room PC`}
          autoComplete="off"
          onChange={(e) => set({ computer: e.target.value })}
        />
      </SettingRow>
      <SettingRow label={t`Address of this server`} description={t`The computer for your TVs must be able to reach this https:// address.`} htmlFor="tvb-url" wide>
        <input
          id="tvb-url"
          className="s-text"
          type="text"
          inputMode="url"
          required
          value={draft.url}
          placeholder="https://seedbox.example.org"
          spellCheck={false}
          autoCapitalize="off"
          autoComplete="off"
          onChange={(e) => set({ url: e.target.value })}
        />
      </SettingRow>
      <SettingRow label={t`Name on TVs`} description={t`The name your TVs show for this server, such as "My media".`} htmlFor="tvb-name">
        <input id="tvb-name" className="s-text" value={draft.name} maxLength={64} placeholder="apitorrent" autoComplete="off" onChange={(e) => set({ name: e.target.value })} />
      </SettingRow>
      <ToggleRow
        label={t`Keep a copy of what plays`}
        description={t`The copies are on the computer for your TVs, so films play on when the connection to this server is slow or drops.`}
        checked={draft.copies}
        onChange={(copies) => set({ copies })}
      >
        <SettingRow label={t`Size limit`} description={t`Copies played longest ago are deleted first. Leave blank for no limit.`} htmlFor="tvb-size">
          <AmountInput id="tvb-size" value={draft.maxSize} unit={t`GiB`} placeholder={t`No limit`} onChange={(maxSize) => set({ maxSize })} />
        </SettingRow>
      </ToggleRow>
      <details className="tvb-more" open={initialAdvanced || undefined}>
        <summary>
          <Trans>Advanced options</Trans>
        </summary>
        <SettingRow
          label={t`Other addresses of this server`}
          description={t`One per line, such as a relay (a reverse proxy) closer to your TVs. Copies come from whichever address is fastest. If one stops working, another is used. Each address gets the API token, so only add addresses you trust.`}
          htmlFor="tvb-others"
          wide
        >
          <LinesInput id="tvb-others" value={draft.otherUrls} placeholder="https://relay.example.org" onChange={(otherUrls) => set({ otherUrls })} />
        </SettingRow>
        {selfSigned && (
          <SettingRow
            label={t`Pairing code`}
            description={t`The computer uses this code to verify this server's self-signed certificate. Every address above must use the same certificate key.`}
            htmlFor="tvb-code"
            wide
          >
            <input
              id="tvb-code"
              className="s-text"
              value={draft.pairingCode}
              spellCheck={false}
              autoCapitalize="off"
              autoComplete="off"
              onChange={(e) => set({ pairingCode: e.target.value })}
            />
          </SettingRow>
        )}
        <SettingRow
          label={t`Network interfaces`}
          description={t`Those of the computer for your TVs, separated by commas, such as eth0. Leave blank to use the one connected to the router.`}
          htmlFor="tvb-interfaces"
        >
          <ListInput id="tvb-interfaces" value={draft.interfaces} placeholder={t`Automatic`} onChange={(interfaces) => set({ interfaces })} />
        </SettingRow>
        <SettingRow label={t`Port`} description={t`Your TVs connect to that computer on this TCP port.`} htmlFor="tvb-port">
          <AmountInput id="tvb-port" value={draft.port} max={65535} placeholder={String(TV_PORT)} onChange={(port) => set({ port })} />
        </SettingRow>
        {draft.copies && (
          <>
            <SettingRow label={t`Keep free on the disk`} description={t`Copies are deleted when the computer for your TVs has less than this free. Leave blank for 5 GiB.`} htmlFor="tvb-free">
              <AmountInput id="tvb-free" value={draft.minFree} unit={t`GiB`} placeholder="5" onChange={(minFree) => set({ minFree })} />
            </SettingRow>
            <SettingRow
              label={t`Folder for the copies`}
              description={t`An existing folder on the computer for your TVs that the program can write to. Leave blank to keep them next to the config file.`}
              htmlFor="tvb-folder"
              wide
            >
              <input
                id="tvb-folder"
                className="s-text"
                value={draft.folder}
                spellCheck={false}
                autoCapitalize="off"
                autoComplete="off"
                onChange={(e) => set({ folder: e.target.value })}
              />
            </SettingRow>
          </>
        )}
      </details>
      {(error ?? problem) && (
        <p className="error-text" role="alert">
          {said(error ?? problem)}
        </p>
      )}
      <div className="actions">
        <button type="button" onClick={onClose}>
          <Trans>Cancel</Trans>
        </button>
        <button type="submit" className="primary" disabled={busy || problem !== null || draft.url.trim() === "" || draft.computer.trim() === ""}>
          <Trans>Create config file</Trans>
        </button>
      </div>
    </form>
  );
}

/** The file is made: what to do with it. */
export function TvBoxMade({ port, busy, error, onSave, onClose }: { port: number; busy: boolean; error: string | null; onSave: () => void; onClose: () => void }) {
  const [file, installer] = [CONFIG_FILE, INSTALLER];
  return (
    <>
      <p>
        <Trans>
          Your config file, <code>{ph({ file })}</code>, is ready. If it wasn&apos;t saved, save it again before you close this, because its API token can&apos;t be shown later.
        </Trans>
      </p>
      <h3>
        <Trans>On Linux</Trans>
      </h3>
      <ol className="tvb-steps">
        <li>
          <a href={INSTALLER_URL} target="_blank" rel="noreferrer noopener">
            <Trans>Download {ph({ installer })}</Trans>
          </a>
        </li>
        <li>
          <Trans>Put both files in the same folder, such as on a USB stick. On the computer for your TVs, open a terminal in that folder.</Trans>
        </li>
        <li>
          <Trans>Run this command there:</Trans>
          <pre>
            <code>{INSTALL_COMMAND}</code>
          </pre>
          <Trans>It downloads apitorrent-dlnad, and sets it up to start with that computer.</Trans>
        </li>
      </ol>
      <h3>
        <Trans>On Windows and macOS</Trans>
      </h3>
      <p>
        <Trans>
          Download <code>apitorrent-dlnad</code> from the{" "}
          <a href={DOWNLOADS_URL} target="_blank" rel="noreferrer noopener">
            latest release
          </a>
          , and start it with the config file in the same folder. On macOS, make it executable first.
        </Trans>
      </p>
      <h3>
        <Trans>Then, on any system</Trans>
      </h3>
      <p>
        <Trans>
          If that computer has a firewall, allow TCP port {ph({ port: String(port) })} and UDP port 1900 from your network. Your TVs then list it with their other media sources.
        </Trans>
      </p>
      <Note>
        <Trans>Anyone with the config file can see and play what this server shares. To stop that, revoke the computer&apos;s access under Shared media access.</Trans>
      </Note>
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      <div className="actions">
        <button type="button" disabled={busy} onClick={onSave}>
          <Trans>Save again</Trans>
        </button>
        <button type="button" className="primary" onClick={onClose}>
          <Trans>Done</Trans>
        </button>
      </div>
    </>
  );
}
