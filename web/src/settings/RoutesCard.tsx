// The picture at the top of Settings → Network: which way each kind of traffic goes, through
// what, and how that is doing. On a narrow screen it is a list.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useId, useState, type CSSProperties, type ReactNode } from "react";

import { said } from "../i18n/said";
import { forwardArrow } from "../i18n/direction";
import type { NetworkOverview } from "../api/generated/NetworkOverview";
import type { NetworkRoutes } from "../api/generated/NetworkRoutes";
import type { RouteStop } from "../api/generated/RouteStop";
import type { Traffic } from "../api/generated/Traffic";
import { CopyableValue } from "../components/CopyableValue";
import {
  IconComputer,
  IconCopy,
  IconDownload,
  IconExternal,
  IconEyeOff,
  IconGlobe,
  IconNetwork,
  IconPeers,
  IconLink,
  IconPlugins,
  IconProxy,
  IconServer,
  IconSettings,
  IconSliders,
  IconTracker,
  IconUpdate,
  IconX,
} from "../components/Icons";
import { Tip } from "../components/Tip";
import { copyText } from "../components/Toast";
import { isDesktop } from "../desktop/bridge";
import { navigate, onAppLink } from "../router";
import { withPrefix } from "../spaces/prefix";
import { showCard } from "./cards";
import { Note, SettingCard } from "./controls";
import {
  addressesOf,
  columnTitle,
  hostPort,
  kindWords,
  offWords,
  picture,
  problems,
  settingsOf,
  stopAbout,
  stopProblem,
  stopTitle,
  stopsAt,
  trafficAbout,
  trafficAt,
  trafficMore,
  trafficTitle,
  waysOf,
  wayWords,
  type Address,
  type LineKind,
  type NodeId,
  type Picture,
} from "./routes";
import "./routes.css";
import { useI2pStatus } from "./useI2pStatus";

/** Pixels from one row to the next, and how high a box is. */
const ROW = 60;
const BOX = 48;

export function RoutesCard({ overview, unsaved }: { overview: NetworkOverview; unsaved: boolean }) {
  const usesI2p = overview.routes.paths.some((p) => p.traffic === "i2p");
  const status = useI2pStatus(usesI2p);
  const i2p = [status?.alone, status?.mixed].flatMap((s) => (s?.state === "up" ? [s.address] : []));
  return <RoutesView overview={overview} i2p={i2p} unsaved={unsaved} page={window.location} />;
}

type Page = Pick<Location, "hostname" | "host" | "origin" | "protocol" | "pathname">;

export function RoutesView({ overview, i2p, unsaved, page }: { overview: NetworkOverview; i2p: readonly string[]; unsaved: boolean; page: Page }) {
  const [space, setSpace] = useState<string | null>(null);
  const own = overview.spaces.find((s) => s.space === space);
  const routes = own?.routes ?? overview.routes;
  const wrong = problems(routes);
  const shown = { routes, overview: own ? { ...overview, server: own.networks } : overview, i2p, page };
  return (
    <SettingCard title={t`Connections at a glance`} description={t`Where each kind of traffic goes now. Point at or select an item for details.`}>
      <div className="routes">
        {overview.spaces.length > 0 && (
          <div className="segmented routes-whose" role="radiogroup" aria-label={t`Whose connections`}>
            {[null, ...overview.spaces.map((s) => s.space)].map((s) => (
              <button key={s ?? ""} type="button" role="radio" aria-checked={s === (own?.space ?? null)} className={s === (own?.space ?? null) ? "active" : undefined} onClick={() => setSpace(s)}>
                {s ?? t`Server`}
              </button>
            ))}
          </div>
        )}
        {/* Another picture has other boxes under the same names. */}
        <Diagram key={own?.space ?? ""} {...shown} />
        {wrong.length > 0 && (
          <ul className="routes-problems" role="status">
            {wrong.map((p) => (
              <li key={p.text}>
                <Bad />
                <span>
                  <strong>{p.traffic}</strong>
                  <span>{p.text}</span>
                  <SettingsLink {...shown} id={p.at} words />
                </span>
              </li>
            ))}
          </ul>
        )}
      </div>
      {unsaved && (
        <Note>
          <Trans>This shows the saved settings. Save your changes to see them here.</Trans>
        </Note>
      )}
    </SettingCard>
  );
}

/** Next to what doesn't work. */
const Bad = () => (
  <span className="routes-bad" aria-hidden="true">
    !
  </span>
);

const Cross = ({ style }: { style?: CSSProperties }) => (
  <span className="routes-cross" style={style}>
    <IconX size={13} />
  </span>
);

/** A piece of a line, for the key and the list. */
const Sample = ({ kind }: { kind: LineKind }) => (
  <span className={`routes-sample routes-${kind}`} aria-hidden="true">
    <svg className="routes-lines" viewBox="0 0 24 10">
      <path d="M0 5H24" />
    </svg>
    {kind === "broken" && <Cross />}
  </span>
);

type Shown = { routes: NetworkRoutes; overview: NetworkOverview; i2p: readonly string[]; page: Page };

function Diagram(props: Shown) {
  const { routes } = props;
  const [picked, setPicked] = useState<NodeId | null>(null);
  const p = picture(routes);
  const lit = picked === null ? null : new Set(trafficAt(routes, picked));
  const pick = (id: NodeId) => setPicked((was) => (was === id ? null : id));
  const kinds = KINDS.filter((k) => p.lines.some((l) => l.kind === k));
  return (
    <>
      <div className="routes-wide" style={{ "--row": `${ROW}px`, "--box": `${BOX}px` } as CSSProperties}>
        <div className="routes-heads" aria-hidden="true">
          {p.columns.map((c, i) => (
            <span key={c} style={{ insetInlineStart: `${columnAt(p, i).left}%` }}>
              {columnTitle(c)}
            </span>
          ))}
        </div>
        <div className="routes-field" role="group" aria-label={t`Where each kind of traffic goes`} style={{ height: p.rows * ROW - (ROW - BOX) }}>
          <Lines picture={p} lit={lit} />
          {p.nodes.map((n) => (
            <Box
              key={n.id}
              {...props}
              id={n.id}
              picked={n.id === picked}
              dim={lit !== null && !trafficAt(routes, n.id).some((k) => lit.has(k))}
              style={{ insetInlineStart: `${columnAt(p, n.column).left}%`, width: `${columnAt(p, n.column).width}%`, top: n.row * ROW }}
              onPick={() => pick(n.id)}
            />
          ))}
        </div>
      </div>
      <List {...props} />
      <ul className="routes-key" aria-label={t`What the lines mean`}>
        {kinds.map((k) => (
          <li key={k}>
            <Sample kind={k} /> {kindWords(k)}
          </li>
        ))}
      </ul>
    </>
  );
}

const KINDS: readonly LineKind[] = ["kept", "any", "inside", "router", "broken"];

/** Where a column is, in % of the width: the first is wider, and gaps fill what is left. */
function columnAt(p: Picture, column: number): { left: number; width: number } {
  const n = p.columns.length;
  const scale = n > 3 ? 1 : 1.2;
  const [first, other] = [23 * scale, 19.6 * scale];
  const gap = n > 1 ? (100 - first - other * (n - 1)) / (n - 1) : 0;
  return column === 0 ? { left: 0, width: first } : { left: first + gap + (column - 1) * (other + gap), width: other };
}

function Lines({ picture: p, lit }: { picture: Picture; lit: ReadonlySet<Traffic> | null }) {
  const height = p.rows * ROW - (ROW - BOX);
  const nodes = new Map(p.nodes.map((n) => [n.id, n]));
  const lines = p.lines.map((l) => {
    const [from, to] = [nodes.get(l.from)!, nodes.get(l.to)!];
    const a = columnAt(p, from.column);
    const x1 = a.left + a.width;
    const x2 = columnAt(p, to.column).left;
    const y1 = (from.row + l.leaves) * ROW + BOX / 2;
    const y2 = (to.row + l.arrives) * ROW + BOX / 2;
    // Past a column in between it goes straight, and turns in the last gap.
    const turn = to.column - from.column > 1 ? columnAt(p, to.column - 1).left + columnAt(p, to.column - 1).width : x1;
    const middle = (turn + x2) / 2;
    return {
      key: `${l.from} ${l.to} ${l.kind}`,
      kind: l.kind,
      dim: lit !== null && !l.traffic.some((k) => lit.has(k)),
      // oxlint-disable-next-line lingui/no-unlocalized-strings -- an SVG path
      d: y1 === y2 ? `M${x1} ${y1}H${x2}` : `M${x1} ${y1}H${turn}C${middle} ${y1} ${middle} ${y2} ${x2} ${y2}`,
      middle: { insetInlineStart: `${middle}%`, top: (y1 + y2) / 2 },
    };
  });
  return (
    <div className="routes-under" aria-hidden="true">
      <svg className="routes-lines" viewBox={`0 0 100 ${height}`} preserveAspectRatio="none">
        {lines.map((l) => (
          <g key={l.key} className={`routes-${l.kind}${l.dim ? " dim" : ""}`}>
            {/* A gap in the lines it crosses, so that they don't seem to meet. */}
            <path className="routes-gap" d={l.d} />
            <path d={l.d} />
          </g>
        ))}
      </svg>
      {lines.map((l) => l.kind === "broken" && !l.dim && <Cross key={l.key} style={l.middle} />)}
    </div>
  );
}

function trafficIcon(k: Traffic): ReactNode {
  switch (k) {
    case "peers":
      return <IconPeers size={14} />;
    case "trackers":
      return <IconTracker size={14} />;
    case "links":
      return <IconLink size={14} />;
    case "requests":
      return <IconPlugins size={14} />;
    case "incoming":
      return <IconDownload size={14} />;
    case "i2p":
      return <IconEyeOff size={14} />;
    case "web":
      return <IconSliders size={14} />;
    case "updates":
      return <IconUpdate size={14} />;
  }
}

function stopIcon(s: RouteStop): ReactNode {
  switch (s.kind) {
    case "proxy":
      return <IconProxy size={14} />;
    case "interface":
      return <IconNetwork size={14} />;
    case "router":
      return <IconServer size={14} />;
    case "internet":
      return <IconGlobe size={14} />;
    case "i2p":
      return <IconEyeOff size={14} />;
    case "browser":
      return <IconComputer size={14} />;
  }
}

/** What a box is and says. */
function about({ routes, overview, i2p, page }: Shown, id: NodeId) {
  if (id.startsWith("t:")) {
    const k = id.slice(2) as Traffic;
    const off = offWords(routes, k);
    return { traffic: k, stop: null, title: trafficTitle(k), icon: trafficIcon(k), more: off ? t({ message: "Off", context: "kind of traffic" }) : trafficMore(k), off, problem: null, words: trafficAbout(k), addresses: [] };
  }
  const stop = routes.stops[Number(id.slice(2))]!;
  let addresses = addressesOf(stop, overview, i2p, page.hostname);
  // The address this page came from works for sure. In the desktop app it is the app's own.
  if (stop.kind === "browser" && !isDesktop() && /^https?:$/.test(page.protocol)) {
    addresses = [{ text: page.host, what: t`address`, href: `${page.origin}/` }, ...addresses.filter((a) => a.text !== page.host)];
  }
  return { traffic: null, stop, title: stopTitle(stop), icon: stopIcon(stop), more: null, off: null, problem: stopProblem(stop), words: stopAbout(stop), addresses };
}

type About = ReturnType<typeof about>;

function Box({ id, picked, dim, style, onPick, ...shown }: Shown & { id: NodeId; picked: boolean; dim: boolean; style: CSSProperties; onPick: () => void }) {
  const a = about(shown, id);
  const [first] = a.addresses;
  const more = a.problem ?? a.more;
  const stopped = a.problem !== null || stopsAt(shown.routes, id);
  const good = !stopped && (a.stop?.kind === "proxy" ? a.stop.reached === true : a.stop?.kind === "interface" && a.stop.name !== null);
  return (
    <div className={`routes-box${picked ? " picked" : ""}${dim ? " dim" : ""}${a.off ? " off" : ""}${stopped ? " problem" : ""}`} style={style}>
      <Tip
        className="routes-tip"
        buttonClassName="routes-name"
        label={a.traffic ? wayWords(shown.routes, a.traffic) : stopLabel(a, stopped)}
        onPress={onPick}
        trigger={
          <>
            <span className="routes-icon">{a.icon}</span>
            <span className="routes-title" dir="auto">{a.title}</span>
            {good && <span className="routes-dot" />}
            {stopped && <Bad />}
          </>
        }
      >
        <Details {...shown} about={a} />
      </Tip>
      <SettingsLink {...shown} id={id} />
      <div className="routes-second">
        {first && !a.problem ? <AddressButton address={first} others={a.addresses.length - 1} /> : more && <span className={a.problem ? "error-text" : "muted"}>{more}</span>}
      </div>
    </div>
  );
}

const stopLabel = (a: About, stopped: boolean) => (stopped ? `${a.title}: ${a.problem ?? kindWords("broken")}` : a.title);

/** An address that opens in a new tab if the browser can get there, and is copied otherwise. */
function AddressButton({ address: a, others }: { address: Address; others: number }) {
  const text = (
    <>
      <span className="routes-address-text">{a.text}</span>
      {others > 0 && <span className="muted" dir="ltr">+{others}</span>}
    </>
  );
  const address = a.text;
  if (a.href) {
    const newTab = isDesktop() ? {} : { target: "_blank" };
    return (
      <a className="routes-address" href={a.href} rel="noreferrer" aria-label={t`Open ${address}`} {...newTab}>
        {text} <IconExternal size={11} />
      </a>
    );
  }
  return (
    <button type="button" className="routes-address" aria-label={t`Copy ${address}`} onClick={() => void copyText(a.text, a.what)}>
      {text} <IconCopy size={11} />
    </button>
  );
}

/** To the settings of a box: an icon, or `words`. */
function SettingsLink({ id, words = false, ...shown }: Shown & { id: NodeId; words?: boolean }) {
  const chosen = shown.overview.server.map((s) => s.interface);
  const to = settingsOf(id, shown.routes, chosen);
  if (!to) return null;
  const { title } = about(shown, id);
  const label = t`Settings for ${title}`;
  const className = words ? "routes-to" : "routes-settings";
  const name = words ? undefined : label;
  const inside = words ? label : <IconSettings size={13} />;
  if ("page" in to) {
    return (
      <a className={className} href={withPrefix(shown.page.pathname, to.page)} aria-label={name} onClick={(e) => onAppLink(e, () => navigate(to.page))}>
        {inside}
      </a>
    );
  }
  return (
    <button type="button" className={className} aria-label={name} onClick={() => showCard(to.card)}>
      {inside}
    </button>
  );
}

/** What pointing at a box tells. */
function Details({ about: a, routes, children }: Shown & { about: About; children?: ReactNode }) {
  const protocol = a.stop?.kind === "proxy" ? a.stop.protocol.toUpperCase() : null;
  return (
    <span className="routes-details">
      <strong>
        {a.title}
        {protocol && <span className="muted"> {protocol}</span>}
      </strong>
      {a.problem && <span className="error-text">{said(a.problem)}</span>}
      <span>{a.words}</span>
      {a.off && <span className="muted">{a.off}</span>}
      {a.traffic && waysOf(routes, a.traffic).map((w, i) => <span key={i}>{w.stops.map((s) => stopWords(s.stop)).join(` ${forwardArrow()} `)}</span>)}
      {a.addresses.map((x) =>
        x.href ? (
          <a key={x.text} href={x.href} rel="noreferrer" {...(isDesktop() ? {} : { target: "_blank" })} onClick={(e) => e.stopPropagation()}>
            {x.text} <IconExternal size={11} />
          </a>
        ) : (
          <CopyableValue key={x.text} value={x.text} what={x.what} />
        ),
      )}
      {children}
    </span>
  );
}

function stopWords(s: RouteStop): string {
  const title = stopTitle(s);
  return s.kind === "proxy" || s.kind === "router" ? `${title} (${hostPort(s.host, s.port)})` : title;
}

/** The same for a narrow screen: each kind of traffic, and what it passes. */
function List(props: Shown) {
  const { routes } = props;
  const name = useId();
  return (
    <ul className="routes-list" aria-label={t`Where each kind of traffic goes`}>
      {picture(routes)
        .nodes.filter((n) => n.column === 0)
        .map((n) => {
          const a = about(props, n.id);
          return (
            <li key={n.id} className={a.off ? "off" : undefined} aria-labelledby={`${name}-${n.id}`}>
              <span className="routes-list-head">
                <Tip
                  className="routes-tip"
                  buttonClassName="routes-name"
                  label={a.title}
                  trigger={
                    <>
                      <span className="routes-icon">{a.icon}</span>
                      <span className="routes-title" id={`${name}-${n.id}`}>
                        {a.title}
                      </span>
                      {a.more && <span className="muted">{a.more}</span>}
                    </>
                  }
                >
                  <Details {...props} about={a} />
                </Tip>
                <SettingsLink {...props} id={n.id} />
              </span>
              {waysOf(routes, a.traffic!).map((way, i) => (
                <span key={i} className="routes-way">
                  {way.stops.map((s) => {
                    const b = about(props, s.id);
                    const stopped = b.problem !== null || (s.kind === "broken" && stopsAt(routes, s.id));
                    return (
                      <span key={s.id} className="routes-hop">
                        <Sample kind={s.kind} />
                        <Tip
                          className="routes-tip"
                          buttonClassName={`routes-chip${stopped ? " problem" : ""}`}
                          label={stopLabel(b, stopped)}
                          trigger={
                            <>
                              {b.title}
                              {stopped && <Bad />}
                            </>
                          }
                        >
                          <Details {...props} about={b}>
                            <SettingsLink {...props} id={s.id} words />
                          </Details>
                        </Tip>
                      </span>
                    );
                  })}
                </span>
              ))}
            </li>
          );
        })}
    </ul>
  );
}
