// Unpacking the archives in a torrent: where to (the same field for the settings' default, a
// group's, and a torrent's own), and in a torrent's details, its setting and how each of its
// archives is doing.

import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState, type ReactNode } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import { describeError } from "../auth/flow";
import type { TorrentArchive } from "../api/generated/TorrentArchive";
import type { TorrentDetail } from "../api/generated/TorrentDetail";
import type { Unpack } from "../api/generated/Unpack";
import { formatBytes } from "../format";
import { NO_UNPACK, canUnpack, describeUnpack, trimUnpack, unpackBusy, unpackProblem } from "./unpackModel";

/** Where archives are unpacked to; whether they are is the caller's. */
export function UnpackFolder({ value, onChange, id, note }: { value: Unpack; onChange: (v: Unpack) => void; id: string; note?: ReactNode }) {
  const problem = unpackProblem(value);
  return (
    <div className="move-fields">
      <label className="field grow" htmlFor={id}>
        <span><Trans>Unpack to</Trans></span>
        <input
          id={id}
          className="mono" dir="ltr"
          value={value.to}
          placeholder={t`Next to each archive`}
          spellCheck={false}
          autoCapitalize="off"
          autoCorrect="off"
          onChange={(e) => onChange({ ...value, to: e.target.value })}
        />
      </label>
      <p className="hint muted">
        <Trans>A full path on the server. Leave blank to unpack next to each archive. Either way, each archive gets a new folder named after it.</Trans>
        {note && <> {note}</>}
      </p>
      {problem && <p className="error-text">{said(problem)}</p>}
    </div>
  );
}

type Mode = "inherit" | "off" | "own";

/** A torrent's own setting, its archives, and a way to unpack them now. */
export function TorrentUnpacking({ id, detail, refetch, readOnly, whose }: { id: string; detail: TorrentDetail; refetch: () => void; readOnly: boolean; whose: ReactNode }) {
  const [editing, setEditing] = useState(false);
  const archives = detail.archives.filter((a) => a.canUnpack);
  return (
    <div className="unpacking">
      {editing ? (
        <SettingEditor
          id={id}
          detail={detail}
          onDone={(saved) => {
            setEditing(false);
            if (saved) refetch();
          }}
        />
      ) : (
        <span className="inline-edit">
          <span>
            {describeUnpack(detail.effectiveUnpack)}
            {whose}
          </span>
          {!readOnly && (
            <button type="button" className="link" onClick={() => setEditing(true)}>
              <Trans>Change</Trans>
            </button>
          )}
        </span>
      )}
      {archives.length > 0 && <Archives archives={archives} />}
      {!readOnly && archives.some(canUnpack) && <UnpackNow id={id} archives={archives} refetch={refetch} />}
    </div>
  );
}

function SettingEditor({ id, detail, onDone }: { id: string; detail: TorrentDetail; onDone: (saved: boolean) => void }) {
  const own = detail.unpack;
  const [mode, setMode] = useState<Mode>(own === null ? "inherit" : own.enabled ? "own" : "off");
  const [value, setValue] = useState<Unpack>({ ...(own ?? detail.effectiveUnpack), enabled: true });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.setUnpack(id, mode === "inherit" ? null : mode === "off" ? NO_UNPACK : trimUnpack(value));
      onDone(true);
    } catch (e) {
      setError(describeError(e));
      setBusy(false);
    }
  };
  const modes: [Mode, string][] = [
    ["inherit", t`Like its group or the settings`],
    ["off", t`Don't unpack`],
    ["own", t`Unpack when it finishes`],
  ];
  return (
    <form
      className="move-editor"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <div className="add-radio-row" role="radiogroup" aria-label={t`Unpacking archives`}>
        {modes.map(([m, words]) => (
          <label key={m} className="check">
            <input type="radio" name="torrent-unpack" checked={mode === m} onChange={() => setMode(m)} />
            {words}
          </label>
        ))}
      </div>
      {mode === "own" && (
        <UnpackFolder id="torrent-unpack-to" value={value} onChange={setValue} note={t`For one torrent, the folder must be inside one of the space's storage roots.`} />
      )}
      <span className="inline-edit">
        <button type="submit" disabled={busy || (mode === "own" && unpackProblem(value) !== null)}>
          <Trans>Save</Trans>
        </button>
        <button type="button" onClick={() => onDone(false)}>
          <Trans>Cancel</Trans>
        </button>
      </span>
      {error && <p className="error-text">{said(error)}</p>}
    </form>
  );
}

function stateWords(a: TorrentArchive): string {
  const files = () => plural(a.files, { one: "# file", other: "# files" });
  switch (a.state) {
    case "notUnpacked":
      return t`Not unpacked`;
    case "waiting":
      return t`Waiting to be unpacked`;
    case "unpacking":
      return t`Unpacking…`;
    case "unpacked":
      return t`Unpacked: ${{ files: files() }}, ${{ size: formatBytes(a.bytes) }}`;
    case "alreadyThere":
      return t`Already unpacked: ${{ files: files() }}, ${{ size: formatBytes(a.bytes) }}`;
    case "failed":
      return a.problem ? t`Couldn't unpack it: ${{ problem: a.problem }}` : t`Couldn't unpack it`;
  }
}

function Archives({ archives }: { archives: readonly TorrentArchive[] }) {
  return (
    <ul className="archives">
      {archives.map((a) => (
        <li key={a.path}>
          <span className="mono" dir="ltr">{a.path}</span>
          {a.parts.length > 1 && <span className="muted"> {plural(a.parts.length, { one: "(# part)", other: "(# parts)" })}</span>}
          <div className={`file-note ${a.state === "failed" ? "error-text" : "muted"}`}>
            {stateWords(a)}
            {a.folder && (
              <>
                {" "}
                <span className="mono" dir="ltr">{a.folder}</span>
              </>
            )}
          </div>
        </li>
      ))}
    </ul>
  );
}

/** "Unpack now", with a password when one is asked for. */
function UnpackNow({ id, archives, refetch }: { id: string; archives: readonly TorrentArchive[]; refetch: () => void }) {
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [asked, setAsked] = useState(false);
  const needsPassword = archives.some((a) => a.needsPassword);
  const unpack = async () => {
    setError(null);
    setAsked(true);
    try {
      await api.unpackTorrent(id, password === "" ? {} : { password });
      setPassword("");
      refetch();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setAsked(false);
    }
  };
  return (
    <form
      className="inline-edit"
      onSubmit={(e) => {
        e.preventDefault();
        void unpack();
      }}
    >
      {needsPassword && (
        <input type="password" aria-label={t`Password for the archives`} placeholder={t`Password`} value={password} autoComplete="off" onChange={(e) => setPassword(e.target.value)} />
      )}
      <button type="submit" disabled={asked || archives.some(unpackBusy) || (needsPassword && password === "")}>
        {needsPassword ? <Trans>Unpack with this password</Trans> : <Trans>Unpack now</Trans>}
      </button>
      {error && <span className="error-text">{said(error)}</span>}
    </form>
  );
}
