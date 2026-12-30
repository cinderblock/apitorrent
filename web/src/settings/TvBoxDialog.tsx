// The config file of `apitorrent-dlnad`, with an API token for shared media in it (`ShowToken`), and
// how to set a computer up with it.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";

import { api } from "../api/client";
import { describeError } from "../auth/flow";
import { saveFile } from "../components/saveFile";
import { desktop, isDesktop } from "../desktop/bridge";
import { said } from "../i18n/said";
import { useSpaceContext } from "../spaces/context";
import { serverBase } from "../spaces/prefix";
import { AddressHelp, AddressList } from "./AddressList";
import { address, filledIn } from "./addresses";
import { AmountInput, ListInput, Note, SettingRow, ToggleRow } from "./controls";
import { TV_PORT, sharesAnything } from "./media";
import { CONFIG_FILE, DOWNLOADS_URL, INSTALLER, INSTALLER_URL, INSTALL_COMMAND, NEW_TV_BOX, codeOf, reachable, tvBoxConfig, tvBoxProblem, type TvBoxDraft } from "./tvBox";

/** The address this server is reached at, as far as this page knows. */
async function ownAddress(): Promise<string> {
  if (!isDesktop()) return reachable(`${location.origin}${serverBase()}`);
  const { profiles, activeId } = await desktop.state();
  const active = profiles.find((p) => p.id === activeId);
  if (!active) return "";
  return reachable(active.mode === "remote" ? active.baseUrl : (active.lan?.publicUrls[0] ?? ""));
}

/** `space`: the one that the token works in. */
export function TvBoxDialog({ token, space, onClose }: { token: string; space: number; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  const ctx = useSpaceContext();
  const [draft, setDraft] = useState<TvBoxDraft>(NEW_TV_BOX);
  const [selfSigned, setSelfSigned] = useState(false);
  const [nothing, setNothing] = useState(false);
  const [config, setConfig] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    dialog.current?.showModal();
    let live = true;
    // Only fills in what can be typed too.
    void ownAddress().then(
      (url) => live && setDraft((d) => (filledIn(d.addresses).length > 0 ? d : { ...d, addresses: [address(url)] })),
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
    // Only a hint, and not everyone may read the settings.
    void api.settings().then(
      (s) => live && setNothing(!sharesAnything(s.media, space)),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [space]);

  async function save(text: string) {
    setBusy(true);
    setError(null);
    // Shown before it is saved: should that fail, the file is still here.
    setConfig(text);
    try {
      if (isDesktop()) await desktop.saveTvConfig(text);
      else saveFile(new Blob([text], { type: "application/yaml" }), CONFIG_FILE);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <dialog ref={dialog} className="dialog wide tvb" onClose={onClose} aria-labelledby={`${id}-title`}>
      <h2 id={`${id}-title`}>
        <Trans>Config file for apitorrent-dlnad</Trans>
      </h2>
      {config === null ? (
        <TvBoxForm
          draft={draft}
          set={(patch) => setDraft((d) => ({ ...d, ...patch }))}
          space={(ctx && ctx.spaces.length > 1 && ctx.spaces.find((s) => s.id === space)?.name) || null}
          nothing={nothing}
          selfSigned={selfSigned}
          busy={busy}
          error={error}
          onSubmit={(e) => {
            e.preventDefault();
            void save(tvBoxConfig(draft, token));
          }}
          onClose={onClose}
        />
      ) : (
        <TvBoxMade port={draft.port || TV_PORT} error={error} busy={busy} onSave={() => void save(config)} onClose={onClose} />
      )}
    </dialog>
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
        <Trans>apitorrent-dlnad runs on a computer on the same network as your TVs, and shows them what this server shares. Its config file has the token you just made.</Trans>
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
      <SettingRow label={t`Addresses of this server`} description={<AddressHelp several={draft.addresses.length > 1} />} htmlFor="tvb-url" wide>
        <AddressList id="tvb-url" value={draft.addresses} onChange={(addresses) => set({ addresses })} />
      </SettingRow>
      <SettingRow label={t`Name on TVs`} description={t`The name your TVs show for this server, such as "My media".`} htmlFor="tvb-name">
        <input id="tvb-name" className="s-text" value={draft.name} maxLength={64} placeholder="apitorrent" autoComplete="off" onChange={(e) => set({ name: e.target.value })} />
      </SettingRow>
      <ToggleRow
        label={t`Keep a copy of what plays`}
        description={t`The copies are on the computer for your TVs, so films keep playing when the connection to this server is slow or drops.`}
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
        <button type="submit" className="primary" disabled={busy || problem !== null || filledIn(draft.addresses).length === 0}>
          <Trans>Download config</Trans>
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
          Your config file, <code>{ph({ file })}</code>, is ready. If it wasn&apos;t saved, save it again before you close this.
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
        <Trans>Anyone with the config file can see and play what this server shares. To stop that, revoke its token under Shared media access.</Trans>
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
