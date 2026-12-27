// Plays one file of a torrent in the page, finished or not: the server moves what the player
// asks for to the front and sends it once it is here. When it can't be played here, it says why
// and offers a link for another player.

import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useId, useRef, useState } from "react";

import { said } from "../i18n/said";
import { api, ApiRequestError } from "../api/client";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { describeError } from "../auth/flow";
import { formatPercent, formatRate } from "../format";
import { baseName, closePlayer, mediaKind, playerUrl, saveTorrentFile, tryFile, type ReadableFile } from "./fileContent";
import { FileLinks } from "./FileLinks";
import { untilBack } from "./reconnect";
import "./filePlayer.css";

/** A pause for data shorter than this isn't worth a word. */
const SAY_AFTER_MS = 1500;

/** How often playing goes on by itself without getting any further. */
const MOST_TRIES = 3;

interface Problem {
  text: string;
  /** Asking again may work. */
  again: boolean;
  /** Starting the torrent would help. */
  paused: boolean;
  /** The picture would stay black. */
  unplayable?: true;
}

/** What a waiting player waits for. */
export function waitingFor(t: Pick<TorrentSummary, "state" | "downloadRate" | "peers">, finished: boolean): string {
  if (finished) return tr`Loading…`;
  if (t.state === "paused") return tr`The torrent is paused, so only the downloaded parts play.`;
  if (t.state === "checking") return tr`Waiting until the torrent's files are checked…`;
  if (t.peers === 0) return tr`Waiting for a peer to download this part from…`;
  return tr`Waiting for this part: ${{ rate: formatRate(t.downloadRate) }} from ${plural({ peers: t.peers }, { one: "# peer", other: "# peers" })}`;
}

interface Props {
  torrent: TorrentSummary;
  file: ReadableFile;
  /** Links to files work with this server and connection. */
  links: boolean;
  readOnly: boolean;
  onClose: () => void;
}

export function PlayerDialog({ torrent, file, links, readOnly, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const media = useRef<HTMLVideoElement & HTMLAudioElement>(null);
  const title = useId();
  const [waiting, setWaiting] = useState(true);
  const [say, setSay] = useState(false);
  const [problem, setProblem] = useState<Problem | null>(null);
  const [reconnecting, setReconnecting] = useState(false);
  const [sharing, setSharing] = useState(false);
  // Where playing stopped, to go on from there.
  const reached = useRef({ time: 0, share: 0 });
  // Where it last went on by itself, and how often it did there.
  const wentOn = useRef({ from: -1, times: 0 });
  // Only the last try's answer counts, and none after the dialog has closed.
  const tries = useRef(0);
  const url = playerUrl(file);
  const kind = mediaKind(file.path) ?? "video";
  const { torrentId, index, number, finished } = file;

  useEffect(() => {
    dialog.current?.showModal();
    const player = media.current;
    return () => {
      tries.current++;
      if (!player) return;
      // Closes its connection, and with it what the file was given ahead of the rest.
      player.pause();
      player.removeAttribute("src");
      player.load();
      closePlayer({ torrentId, index, number });
    };
  }, [torrentId, index, number]);

  useEffect(() => {
    if (!waiting) {
      setSay(false);
      return;
    }
    const timer = setTimeout(() => setSay(true), SAY_AFTER_MS);
    return () => clearTimeout(timer);
  }, [waiting]);

  async function failed() {
    const player = media.current;
    const code = player?.error?.code;
    // Closing takes the source away, which isn't a problem.
    if (!player || code === undefined) return;
    const mine = ++tries.current;
    const { time: from, share } = reached.current;
    const started = from > 0;
    const played = !player.paused;
    let found: Problem;
    try {
      const wasGone = await untilBack(() => tryFile(file, share), {
        // One that never played has nothing to go on with.
        over: () => !started || mine !== tries.current,
        onGone: () => setReconnecting(true),
      });
      if (mine !== tries.current) return;
      const cut = wasGone || (code === MediaError.MEDIA_ERR_NETWORK && (finished || torrent.state !== "paused"));
      const times = wentOn.current.from === from ? wentOn.current.times : 0;
      if (started && cut && times < MOST_TRIES) {
        wentOn.current = { from, times: times + 1 };
        again(played);
        return;
      }
      // The server has it: the player couldn't use it, or lost the connection.
      const broke = started && code === MediaError.MEDIA_ERR_NETWORK;
      found = !broke
        ? { text: tr`This browser can't play this file's format. Try another player.`, again: false, paused: false, unplayable: true }
        : !finished && torrent.state === "paused"
          ? { text: tr`The torrent is paused, so only the downloaded parts play.`, again: true, paused: true }
          : { text: tr`The connection to the server was lost.`, again: true, paused: false };
    } catch (e) {
      const why = e instanceof ApiRequestError ? e.code : "";
      found = { text: describeError(e) ?? "", again: true, paused: why === "file_stopped" };
    }
    if (mine !== tries.current) return;
    setReconnecting(false);
    setWaiting(false);
    setProblem(found);
    if (!found.again && links) setSharing(true);
  }

  const again = useCallback((play = true) => {
    const player = media.current;
    if (!player) return;
    setProblem(null);
    setReconnecting(false);
    setWaiting(play);
    const from = reached.current.time;
    const speed = player.playbackRate;
    player.load();
    const goOn = () => {
      player.currentTime = from;
      player.playbackRate = speed;
    };
    if (from > 0) player.addEventListener("loadedmetadata", goOn, { once: true });
    if (!play) return;
    // A browser may want a click first; its controls are there for that.
    player.play().catch(() => {});
  }, []);

  async function start() {
    try {
      await api.resume(torrent.id);
      again();
    } catch (e) {
      setProblem({ text: describeError(e) ?? "", again: true, paused: true });
    }
  }

  function note() {
    const p = media.current;
    if (!p || p.error || p.currentTime === 0) return;
    reached.current = { time: p.currentTime, share: Number.isFinite(p.duration) ? p.currentTime / p.duration : 0 };
  }

  const events = {
    onPlaying: () => setWaiting(false),
    onCanPlay: () => setWaiting(false),
    onWaiting: () => setWaiting(true),
    onSeeking: () => {
      setWaiting(true);
      note();
    },
    onSeeked: () => setWaiting(false),
    onError: () => void failed(),
    onTimeUpdate: note,
  };

  return (
    <dialog
      ref={dialog}
      className={`dialog player-dialog${kind === "audio" ? " player-audio" : ""}`}
      onClose={onClose}
      aria-labelledby={title}
    >
      <h2 id={title} className="file-dialog-title">
        {baseName(file.path)}
      </h2>
      {kind === "audio" ? (
        <audio ref={media} src={url} controls autoPlay preload="auto" {...events} />
      ) : (
        <video ref={media} src={url} controls autoPlay playsInline preload="auto" hidden={problem?.unplayable} {...events} />
      )}
      <div className="player-status" role="status">
        {problem ? (
          <p className="error-text">{said(problem.text)}</p>
        ) : reconnecting ? (
          <p className="muted">
            <Trans>Reconnecting…</Trans>
          </p>
        ) : waiting && say ? (
          <p className="muted">{waitingFor(torrent, finished)}</p>
        ) : (
          !finished && (
            <p className="muted">
              <Trans>{ph({ percent: formatPercent(file.progress) })} of this file is downloaded. The part you're playing downloads first.</Trans>
            </p>
          )
        )}
        {!problem && !file.seekable && (
          <p className="muted">
            <Trans>This file is compressed in its archive, so skipping ahead or back takes longer.</Trans>
          </p>
        )}
      </div>
      {sharing && <FileLinks to={{ torrentId, space: torrent.space, file: index, inside: number === null ? null : file.path, folder: null, name: baseName(file.path) }} />}
      <div className="actions">
        {links && !sharing && (
          <button type="button" className="actions-start" onClick={() => setSharing(true)}>
            <Trans>Open in another player…</Trans>
          </button>
        )}
        {problem?.paused && !readOnly && torrent.state === "paused" && (
          <button type="button" className="primary" onClick={() => void start()}>
            <Trans>Resume the torrent</Trans>
          </button>
        )}
        {problem?.again && (
          <button type="button" onClick={() => again()}>
            <Trans>Try again</Trans>
          </button>
        )}
        {finished && (
          <button
            type="button"
            onClick={() =>
              void saveTorrentFile(file).catch((e: unknown) =>
                setProblem({ text: describeError(e) ?? "", again: false, paused: false }),
              )
            }
          >
            <Trans context="save the file here">Download</Trans>
          </button>
        )}
        <button type="button" onClick={() => dialog.current?.close()}>
          <Trans>Close</Trans>
        </button>
      </div>
    </dialog>
  );
}
