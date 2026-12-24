// How the connections to the proxy and to the I2P router go: what's wrong with a choice, and
// what is sent. No React here.

import { t } from "@lingui/core/macro";

import type { ProxySettings } from "../api/generated/ProxySettings";
import type { ProxyWay } from "../api/generated/ProxyWay";
import type { RouterProxy } from "../api/generated/RouterProxy";
import type { RouterWay } from "../api/generated/RouterWay";

export function newRouterProxy(): RouterProxy {
  return { type: "socks5", host: "", port: 1080, username: "", passwordSet: false };
}

/** What has to be fixed before the way to the proxy can be saved. */
export function proxyWayProblem(way: ProxyWay): string | null {
  if (way.via === "own" && way.interface.trim() === "") return t`Choose a network interface for the connection to the proxy, or type its name.`;
  return null;
}

/** The same for the way to the I2P router. */
export function routerWayProblem(way: RouterWay): string | null {
  if (way.via !== "own") return null;
  if (way.interface === null && way.proxy === null) return t`Choose a network interface, a proxy, or both for the connection to the I2P router.`;
  if (way.interface?.trim() === "") return t`Choose a network interface for the connection to the I2P router, or type its name.`;
  if (way.proxy?.host.trim() === "") return t`Enter the host of the proxy for the I2P router.`;
  if (way.proxy?.port === 0) return t`Enter the port of the proxy for the I2P router.`;
  return null;
}

/** The way to the proxy as it is sent. One left unfinished while there is no proxy is dropped. */
export function proxyWayFor({ type, way }: Pick<ProxySettings, "type" | "way">): ProxyWay {
  if (type === "none" && proxyWayProblem(way) !== null) return { via: "asTorrents" };
  return way.via === "own" ? { ...way, interface: way.interface.trim() } : way;
}

export function trimRouterWay(way: RouterWay): RouterWay {
  if (way.via !== "own") return way;
  return { ...way, interface: way.interface?.trim() ?? null, proxy: way.proxy && { ...way.proxy, host: way.proxy.host.trim() } };
}
