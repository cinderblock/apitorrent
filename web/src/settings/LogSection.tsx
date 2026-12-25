// Settings → Log: the server's own log, live. The server sends what is new since the last
// line seen; filtering happens here.

import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { said } from "../i18n/said";
import { logApi, logFilePath } from "../api/client";
import type { LogLevel } from "../api/generated/LogLevel";
import type { ServerLogPage } from "../api/generated/ServerLogPage";
import { saveFile } from "../components/saveFile";
import { desktop, isDesktop } from "../desktop/bridge";
import { formatDateTime, formatUtc } from "../format";
import { Empty, SettingCard } from "./controls";
import { filterLog, hasDetails, joinLog, logDay, logTime, shortTarget, type LogDetail, type Zone } from "./log";

const POLL_MS = 2000;
/** Lines shown at first, and how many more each time. */
const SHOWN = 1000;

const LEVEL: Record<LogLevel, string> = {
  trace: t`Trace`,
  debug: t`Debug`,
  info: t`Info`,
  warn: t`Warning`,
  error: t`Error`,
};

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export function LogSection() {
  const [log, setLog] = useState<ServerLogPage | null>(null);
  const [error, setError] = useState<string | null>(null);
  const latest = useRef<ServerLogPage | null>(null);

  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      try {
        const old = latest.current;
        let next = await logApi.lines(old?.entries.at(-1)?.seq);
        // The server restarted, so what was asked for makes no sense to it: start again.
        if (old && old.started !== next.started) next = await logApi.lines();
        if (stopped) return;
        latest.current = joinLog(old, next);
        setLog(latest.current);
        setError(null);
      } catch (e) {
        if (!stopped) setError(message(e));
      }
      if (!stopped) timer = setTimeout(() => void poll(), POLL_MS);
    };
    void poll();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, []);

  async function save() {
    try {
      if (isDesktop()) await desktop.saveLog(logFilePath());
      else saveFile(await logApi.file(), "apitorrent-log.txt");
    } catch (e) {
      setError(message(e));
    }
  }

  return <LogView log={log} error={error} onSave={() => void save()} />;
}

export function LogView({ log, error, onSave }: { log: ServerLogPage | null; error: string | null; onSave: () => void }) {
  const [detail, setDetail] = useState<LogDetail>("all");
  const [text, setText] = useState("");
  const [zone, setZone] = useState<Zone>("local");
  const [most, setMost] = useState(SHOWN);
  // The newest line stays in view until the person scrolls up to read.
  const [following, setFollowing] = useState(true);
  const list = useRef<HTMLDivElement>(null);

  const lines = useMemo(() => filterLog(log?.entries ?? [], detail, text), [log, detail, text]);
  const shown = lines.slice(-most);
  const more = lines.length - shown.length;

  useLayoutEffect(() => {
    if (following && list.current) list.current.scrollTop = list.current.scrollHeight;
  }, [following, lines, zone]);

  const details: readonly (readonly [LogDetail, string])[] = [
    ["all", t`Everything`],
    ...(hasDetails(log?.entries ?? []) ? [["info", t`Info and above`] as const] : []),
    ["warn", t`Warnings and errors`],
    ["error", t`Errors`],
  ];

  return (
    <SettingCard
      title={t`Server log`}
      description={
        <>
          <Trans>The newest lines are at the bottom. Passwords, tokens, and tracker passkeys are left out.</Trans>{" "}
          {log && <Since log={log} />}
        </>
      }
    >
      <div className="log-tools">
        <div className="segmented" role="group" aria-label={t`Show`}>
          {details.map(([value, label]) => (
            <button key={value} type="button" className={detail === value ? "active" : ""} aria-pressed={detail === value} onClick={() => setDetail(value)}>
              {label}
            </button>
          ))}
        </div>
        <input
          type="search"
          className="s-text log-filter"
          value={text}
          placeholder={t`Filter`}
          aria-label={t`Show only lines with these words`}
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => setText(e.target.value)}
        />
        <div className="segmented" role="group" aria-label={t`Times`}>
          {(["local", "utc"] as const).map((z) => (
            <button key={z} type="button" className={zone === z ? "active" : ""} aria-pressed={zone === z} onClick={() => setZone(z)}>
              {z === "local" ? t`Local time` : "UTC"}
            </button>
          ))}
        </div>
        <button type="button" disabled={!log} onClick={onSave}>
          <Trans context="save the file here">Download</Trans>
        </button>
      </div>
      {error && <p className="error-text" role="alert">{said(error)}</p>}
      {!log && !error && <p className="muted"><Trans>Loading…</Trans></p>}
      {log && lines.length === 0 && (
        <Empty>{log.entries.length === 0 ? <Trans>Nothing logged yet.</Trans> : <Trans>No lines match. New ones that do will show here.</Trans>}</Empty>
      )}
      {lines.length > 0 && (
        <div className="log-box">
          <div
            ref={list}
            className="log-lines"
            role="log"
            aria-live="off"
            aria-label={t`Server log`}
            tabIndex={0}
            onScroll={(e) => {
              const el = e.currentTarget;
              setFollowing(el.scrollHeight - el.scrollTop - el.clientHeight < 24);
            }}
          >
            {more > 0 && (
              <button type="button" className="link log-more" onClick={() => setMost(most + SHOWN)}>
                {plural(more, { one: "Show # older line", other: "Show older lines (# more)" })}
              </button>
            )}
            {shown.map((l, i) => {
              const day = logDay(l.time, zone);
              const before = shown[i - 1];
              return (
                <Fragment key={l.seq}>
                  {(!before || logDay(before.time, zone) !== day) && <div className="log-day">{day}</div>}
                  <div className={`log-line log-${l.level}`}>
                    <time dateTime={new Date(l.time).toISOString()}>{logTime(l.time, zone)}</time>
                    <span className="log-level">{LEVEL[l.level]}</span>
                    <span className="log-message">
                      <span className="log-target">{shortTarget(l.target)}</span> {l.message}
                    </span>
                  </div>
                </Fragment>
              );
            })}
          </div>
          {!following && (
            <button type="button" className="log-follow" onClick={() => setFollowing(true)}>
              <Trans>Follow the newest</Trans>
            </button>
          )}
        </div>
      )}
    </SettingCard>
  );
}

function Since({ log }: { log: ServerLogPage }) {
  const first = log.entries[0];
  const ms = log.incomplete && first ? first.time : log.started;
  const when = formatDateTime(ms);
  const utc = formatUtc(ms);
  return log.incomplete ? (
    <Trans>
      Only the newest lines are kept, here from {when} <small>({utc})</small>.
    </Trans>
  ) : (
    <Trans>
      The log starts empty each time the server starts, most recently {when} <small>({utc})</small>.
    </Trans>
  );
}
