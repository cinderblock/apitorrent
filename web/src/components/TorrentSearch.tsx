// Searching for torrents and Usenet posts in the Add dialog. The server asks every source that its plugins
// offer at once; results show as each answers, and one that fails only says so. What the
// person picks joins the dialog's list of what to add. The links stay on the server.

import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";

import { said } from "../i18n/said";
import { api, ApiRequestError } from "../api/client";
import type { SearchResult } from "../api/generated/SearchResult";
import type { SearchSources } from "../api/generated/SearchSources";
import type { SearchState } from "../api/generated/SearchState";
import { isDesktop } from "../desktop/bridge";
import { formatBytes } from "../format";
import { navigate } from "../router";
import { wantedResult, type Wanted } from "./addTorrentModel";
import {
  DEFAULT_VIEW,
  formatAge,
  indexersOf,
  shownResults,
  sortedBy,
  type SearchSort,
  type SearchView,
} from "./torrentSearchModel";
import "./torrentSearch.css";

/** How many results are drawn at first, and how many more each time. */
const PAGE = 100;

const describeError = (err: unknown) => (err instanceof ApiRequestError ? err.message : String(err));

interface Picking {
  /** The keys of what is picked. */
  picked: ReadonlySet<string>;
  onPick: (picked: Wanted) => void;
  onUnpick: (key: string) => void;
}

interface Props extends Picking {
  /** They may set up what is searched. */
  serverAdmin: boolean;
  /** Close the dialog. */
  onClose: () => void;
}

/** Enter in a field here must not submit the dialog's form, which adds torrents. */
function onEnter(e: KeyboardEvent, run?: () => void) {
  if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
  e.preventDefault();
  run?.();
}

export function TorrentSearch({ picked, onPick, onUnpick, serverAdmin, onClose }: Props) {
  const id = useId();
  const [sources, setSources] = useState<SearchSources | null>(null);
  const [sourcesError, setSourcesError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<SearchState | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Goes up with every search, so that what comes in for an earlier one is dropped.
  const turn = useRef(0);
  const searches = useRef<string[]>([]);
  const pickedNow = useRef(picked);
  useEffect(() => {
    pickedNow.current = picked;
  }, [picked]);

  /** Let the server forget the searches that nothing is picked from. */
  function endUnused() {
    searches.current = searches.current.filter((search) => {
      if ([...pickedNow.current].some((key) => key.startsWith(`${search}/`))) return true;
      // The server forgets them by itself too, only later.
      void api.endSearch(search).catch(() => {});
      return false;
    });
  }

  useEffect(() => {
    let live = true;
    api.searchSources().then(
      (s) => {
        if (live) setSources(s);
      },
      (err: unknown) => {
        // An older server, or a space the person can't add to: there is no search here.
        const none = err instanceof ApiRequestError && (err.status === 404 || err.status === 403);
        if (live && !none) setSourcesError(describeError(err));
      },
    );
    return () => {
      live = false;
      turn.current++;
      endUnused();
    };
  }, []);

  async function search() {
    if (query.trim() === "") return;
    const mine = ++turn.current;
    endUnused();
    setStarting(true);
    setError(null);
    try {
      let state = await api.startSearch(query);
      searches.current.push(state.id);
      if (turn.current !== mine) return endUnused();
      while (turn.current === mine) {
        setFound(state);
        setStarting(false);
        if (state.done) break;
        state = await api.searchState(state.id, state.version);
      }
    } catch (err) {
      if (turn.current === mine) {
        setStarting(false);
        setError(describeError(err));
      }
    }
  }

  if (sourcesError) {
    return (
      <p className="error-text add-hint" role="alert">
        <Trans>Search isn&apos;t available: {sourcesError}</Trans>
      </p>
    );
  }
  if (!sources) return null;
  if (sources.sources.length === 0 && sources.problems.length === 0) {
    if (!serverAdmin) return null;
    return (
      <p className="add-create">
        <Trans>Want to search for torrents here?</Trans>{" "}
        <button
          type="button"
          className="link"
          onClick={() => {
            onClose();
            navigate("/plugins#plugin-torznab");
          }}
        >
          <Trans>Set up a search plugin…</Trans>
        </button>
      </p>
    );
  }

  return (
    <div className="torrent-search">
      <div className="field torrent-search-field" role="search">
        <label htmlFor={`${id}-query`}>
          <Trans>Search your indexers</Trans>
        </label>
        <div className="torrent-search-row">
          <input
            id={`${id}-query`}
            type="search"
            enterKeyHint="search"
            maxLength={300}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => onEnter(e, () => void search())}
            placeholder={plural({ count: sources.sources.length }, { one: "Searches # source", other: "Searches # sources at once" })}
          />
          <button type="button" disabled={starting || query.trim() === ""} onClick={() => void search()}>
            <Trans>Search</Trans>
          </button>
        </div>
      </div>
      {sources.problems.map((p) => (
        <p key={p.plugin} className="error-text add-hint">
          <Trans>
            The plugin {ph({ plugin: p.plugin })} can&apos;t search: {ph({ error: p.error })}
          </Trans>
        </p>
      ))}
      {error && (
        <p className="error-text add-hint" role="alert">
          {said(error)}
        </p>
      )}
      {found && <SearchResults key={found.id} found={found} picked={picked} onPick={onPick} onUnpick={onUnpick} />}
    </div>
  );
}

const COLUMNS: ReadonlyArray<[SearchSort, string]> = [
  ["title", tr`Name`],
  ["size", tr`Size`],
  ["seeders", tr`Seeders`],
  ["published", tr`Age`],
];

export function SearchResults({ found, ...picking }: Picking & { found: SearchState }) {
  const id = useId();
  const [view, setView] = useState<SearchView>(DEFAULT_VIEW);
  const [limit, setLimit] = useState(PAGE);
  const shown = useMemo(() => shownResults(found.results, view), [found.results, view]);
  const indexers = useMemo(() => indexersOf(found.results), [found.results]);
  const now = Date.now();

  const waiting = found.sources.filter((s) => s.status === "searching");
  const failed = found.sources.filter((s) => s.status === "failed");
  const change = (more: Partial<SearchView>) => {
    setView({ ...view, ...more });
    setLimit(PAGE);
  };

  const count =
    shown.length === found.results.length
      ? plural({ count: found.results.length }, { one: "# result", other: "# results" })
      : tr`${{ shown: shown.length }} of ${{ total: found.results.length }} results shown`;

  return (
    <div className="search-found">
      <p className="add-hint" role="status">
        {found.done && found.results.length === 0 ? <Trans>Nothing found for “{ph({ query: found.query })}”.</Trans> : count}
        {waiting.length > 0 && (
          <>
            {" · "}
            <Trans>waiting for {ph({ names: waiting.map((s) => s.source.name).join(", ") })}</Trans>
          </>
        )}
      </p>
      {failed.length > 0 && (
        <ul className="search-failed">
          {failed.map((s) => (
            <li key={`${s.source.plugin}/${s.source.id}`} className="error-text">
              <bdi>{s.source.name}</bdi>: {s.error}
            </li>
          ))}
        </ul>
      )}
      {found.results.length > 0 && (
        <>
          <div className="search-filters">
            <input
              type="search"
              aria-label={tr`Filter results by name`}
              placeholder={tr`Filter by name…`}
              value={view.text}
              onChange={(e) => change({ text: e.target.value })}
              onKeyDown={(e) => onEnter(e)}
            />
            <label htmlFor={`${id}-seeders`}>
              <Trans>Min. seeders</Trans>
            </label>
            <input
              id={`${id}-seeders`}
              className="search-min"
              type="number"
              min={0}
              value={view.minSeeders === 0 ? "" : view.minSeeders}
              placeholder="0"
              onChange={(e) => change({ minSeeders: Math.max(0, Math.trunc(Number(e.target.value)) || 0) })}
              onKeyDown={(e) => onEnter(e)}
            />
          </div>
          {indexers.length > 1 && (
            <div className="add-presets" role="group" aria-label={tr`Show only results from`}>
              {indexers.map(({ name, count: n }) => {
                const on = view.indexers.includes(name);
                return (
                  <button
                    key={name}
                    type="button"
                    aria-pressed={on}
                    className={`add-preset-chip ${on ? "is-active" : ""}`}
                    onClick={() => change({ indexers: on ? view.indexers.filter((i) => i !== name) : [...view.indexers, name] })}
                  >
                    {name} <span className="muted">{n}</span>
                  </button>
                );
              })}
            </div>
          )}
          <div className="search-table-wrap">
            <table className="search-table">
              <thead>
                <tr>
                  <td />
                  {COLUMNS.map(([key, text]) => (
                    <th
                      key={key}
                      className={`search-${key}`}
                      aria-sort={view.sort === key ? (view.descending ? "descending" : "ascending") : undefined}
                    >
                      <button type="button" onClick={() => setView(sortedBy(view, key))}>
                        {text}
                        <span aria-hidden="true">{view.sort === key ? (view.descending ? " ↓" : " ↑") : ""}</span>
                      </button>
                    </th>
                  ))}
                  <th className="search-indexer">
                    <Trans>Indexer</Trans>
                  </th>
                </tr>
              </thead>
              <tbody>
                {shown.slice(0, limit).map((r) => (
                  <ResultRow key={r.id} search={found.id} result={r} now={now} {...picking} />
                ))}
              </tbody>
            </table>
            {shown.length > limit && (
              <button type="button" className="link search-more" onClick={() => setLimit(limit + PAGE)}>
                {tr`Show ${{ count: Math.min(PAGE, shown.length - limit) }} more`}
              </button>
            )}
          </div>
        </>
      )}
    </div>
  );
}

function ResultRow({
  search,
  result: r,
  now,
  picked,
  onPick,
  onUnpick,
}: Picking & { search: string; result: SearchResult; now: number }) {
  const id = useId();
  const wanted = wantedResult(search, r);
  const on = picked.has(wanted.key);
  return (
    <tr className={on ? "is-picked" : undefined}>
      <td className="search-pick">
        <input id={id} type="checkbox" checked={on} onChange={() => (on ? onUnpick(wanted.key) : onPick(wanted))} />
      </td>
      <td className="search-title">
        <label htmlFor={id} dir="auto">{r.title}</label>{" "}
        {r.torrent !== null && (
          <span className="add-pill add-pill-warn">
            <Trans>Already in this space</Trans>
          </span>
        )}{" "}
        {r.kind === "usenet" && (
          <span className="add-pill">
            <Trans>Usenet</Trans>
          </span>
        )}{" "}
        {r.details && (
          // The desktop app opens it in the browser when its window would navigate away.
          <a href={r.details} rel="noreferrer noopener" {...(isDesktop() ? {} : { target: "_blank" })}>
            <Trans>Details</Trans>
          </a>
        )}
      </td>
      <td className="search-size">{r.size === null ? "–" : formatBytes(r.size)}</td>
      <td className="search-seeders">
        {r.seeders ?? "–"}
        {r.leechers !== null && <span className="muted"> / {r.leechers}</span>}
      </td>
      <td className="search-published">
        {r.published === null ? "–" : <time dateTime={new Date(r.published).toISOString()}>{formatAge(r.published, now)}</time>}
      </td>
      <td className="search-indexer">{r.indexers.join(", ")}</td>
    </tr>
  );
}
