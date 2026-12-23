# Which way each connection goes, and a picture of it

Follows [`i2p.md`](i2p.md) and [`network-sets.md`](network-sets.md). Branch `connection-routes`.

## Goal

What the user asked for (2026-12-23):

- By default, traffic goes through every reasonable layer that is set up: the network interfaces
  (a VPN), and the proxy.
- More flexibility than that. I2P is a kind of tunnel, so the connection to its router can go
  through the other layers, have settings of its own, or be direct.
- A small diagram of all connections, like the one T3 Code has for its machines.

## Decided by the user, 2026-12-23

1. The diagram goes at the top of Settings → Network, as in the mockup. With more tooltips, icons
   that are links, and addresses with ports. Pressing one opens it where the browser can be
   expected to reach it, and copies it where it can't.
2. The connection to the proxy gets the same three choices as the one to the I2P router.

## How it is now

- The connection to an I2P router on this computer is direct, over loopback. One to a router
  elsewhere uses the server's network interfaces and never the proxy (`way_to` in
  `crates/apitorrent-engine/src/i2p.rs`).
- The connection to a proxy always uses the network interfaces of what goes through it.
- So with torrents kept on a VPN, a router or a proxy on the home network can't be reached.
- How an I2P router itself reaches the internet is set in the router. apitorrent can't change it.

## Proposed

**A way for the connection to the I2P router** (`I2pSettings.way`), for a router elsewhere:

- *Same as torrents*, the default: the network interfaces, and the proxy when peers go through it.
- *Its own*: network interfaces, and optionally a proxy, of its own. Fails closed like the others.
- *Direct*: no chosen interface and no proxy. The UI says what that shows, and to whom.

A router on this computer is always reached over loopback. A settings update without `way` keeps
the stored one. When the default can't reach a router with a private address, the problem names the
other two choices; nothing switches by itself.

This changes what 0.5.0 does with a router elsewhere while a proxy is on: it goes through it.

**The diagram**, at the top of Settings → Network: kinds of traffic, what they go through (proxy, I2P
router), network interfaces, and what is reached. It shows the saved settings with live state: up,
can't connect, turned off, doesn't use the VPN. Pressing a box shows its connections and opens its
settings. A space with interfaces of its own gets its own view. Narrow screens and screen readers get
the same as a list.

**One source of truth.** The daemon works out the routes and `GET /network` gives them, so the
diagram can't disagree with what the engine does.

## Steps

1. [x] The user's answers
2. [ ] Engine: the ways to the I2P router and to the proxy, with leak tests for each choice
3. [ ] Core, API: the setting, and the routes in `GET /network`
4. [ ] Web: the choice in the I2P card, the diagram, translations, text review
5. [ ] Docs, `features.json`, OpenAPI

## Things not to do

- No silent fallback from one way to another.
